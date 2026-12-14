import AppKit
import SwiftUI

extension View {
    /// Applies the store's theme to this window's content: sets `\.theme`, the window's appearance
    /// (light, dark or following macOS), its background (also under the title bar and toolbar), and
    /// the accent as SwiftUI's tint. Apply it to the root view of every window, including Settings.
    ///
    /// - Parameter tintsControls: set SwiftUI's `.tint` to the theme accent. With the System theme the
    ///   tint is left alone so the app's own accent handling stays as it is.
    public func tetherTheme(_ store: ThemeStore, tintsControls: Bool = true) -> some View {
        modifier(ThemeRootModifier(store: store, tintsControls: tintsControls))
    }

    /// Gives a sidebar column the theme's sidebar colour. Translucent themes keep the system's glass
    /// sidebar (it picks up the themed window behind it) and add a light wash of the sidebar colour;
    /// opaque themes paint it solid. The System theme changes nothing. Apply to the sidebar's `List`.
    public func themedSidebar() -> some View {
        modifier(ThemedSidebarModifier())
    }

    /// Paints a column (detail, inspector, form) with a theme surface and hides the scroll
    /// background of lists and forms inside so the surface shows. Nothing changes with System.
    public func themedBackground(_ token: ThemeToken = .windowBackground) -> some View {
        modifier(ThemedBackgroundModifier(token: token))
    }
}

struct ThemeRootModifier: ViewModifier {
    let store: ThemeStore
    let tintsControls: Bool

    func body(content: Content) -> some View {
        ThemeRoot(store: store, tintsControls: tintsControls) { content }
    }
}

private struct ThemeRoot<Content: View>: View {
    let store: ThemeStore
    let tintsControls: Bool
    @ViewBuilder let content: () -> Content
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme = store.resolvedTheme(for: ThemeScheme(colorScheme))
        content()
            .environment(\.theme, theme)
            .tint(tintsControls && !theme.isSystem ? theme.color(.accent) : nil)
            .containerBackground(for: .window) {
                if theme.isSystem {
                    // The window's own background: a clear container background removes it, and
                    // split-view detail columns then draw white.
                    Color(nsColor: .windowBackgroundColor)
                } else {
                    theme.color(.windowBackground)
                }
            }
            // The toolbar draws its own system background over each column, which stays white or
            // grey whatever the theme. Hiding it lets the themed window background show through.
            .toolbarBackgroundVisibility(theme.isSystem ? .automatic : .hidden, for: .windowToolbar)
            .background {
                WindowThemeBridge(theme: theme, forcedScheme: store.forcedScheme)
                    .frame(width: 0, height: 0)
                    .accessibilityHidden(true)
            }
    }
}

struct ThemedSidebarModifier: ViewModifier {
    @Environment(\.theme) private var theme

    func body(content: Content) -> some View {
        if theme.isSystem {
            content
        } else {
            content
                .scrollContentBackground(theme.opaqueSidebar ? .hidden : .automatic)
                .background(theme.color(.sidebarBackground).opacity(theme.opaqueSidebar ? 1 : 0.45))
        }
    }
}

struct ThemedBackgroundModifier: ViewModifier {
    let token: ThemeToken
    @Environment(\.theme) private var theme

    func body(content: Content) -> some View {
        if theme.isSystem {
            content
        } else {
            content
                .scrollContentBackground(.hidden)
                .background(theme.color(token))
        }
    }
}

// MARK: - AppKit bridge

/// Reaches the `NSWindow` SwiftUI cannot style: its appearance, background colour (seen under the
/// title bar, toolbar and while resizing) and title bar transparency. Restores what it changed when
/// the System theme comes back.
struct WindowThemeBridge: NSViewRepresentable {
    let theme: ResolvedTheme
    let forcedScheme: ThemeScheme?

    func makeNSView(context: Context) -> BridgeView {
        BridgeView()
    }

    func updateNSView(_ view: BridgeView, context: Context) {
        view.theme = theme
        view.forcedScheme = forcedScheme
        view.apply()
    }

    final class BridgeView: NSView {
        var theme: ResolvedTheme?
        var forcedScheme: ThemeScheme?
        private var original: (background: NSColor, transparentTitlebar: Bool)?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            apply()
        }

        func apply() {
            guard let window, let theme else { return }
            let appearance = forcedScheme.flatMap { NSAppearance(named: $0 == .dark ? .darkAqua : .aqua) }
            if window.appearance?.name != appearance?.name {
                window.appearance = appearance
            }
            if theme.isSystem {
                if let original {
                    window.backgroundColor = original.background
                    window.titlebarAppearsTransparent = original.transparentTitlebar
                    self.original = nil
                }
            } else {
                if original == nil {
                    original = (window.backgroundColor, window.titlebarAppearsTransparent)
                }
                window.backgroundColor = theme.nsColor(.windowBackground)
                window.titlebarAppearsTransparent = true
            }
        }
    }
}

extension ThemeStore {
    /// Applies the forced appearance to the whole app (menus, alerts, panels and windows that do not
    /// use `.tetherTheme`). Call once at launch and whenever the selection changes, or leave it to
    /// per-window `.tetherTheme`.
    public func applyAppAppearance(to application: NSApplication = .shared) {
        application.appearance = forcedScheme.flatMap { NSAppearance(named: $0 == .dark ? .darkAqua : .aqua) }
    }
}
