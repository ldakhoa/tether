import AppKit
import Foundation
import SwiftUI
import Testing
import TetherLookin
import TetherLookinTesting

@testable import TetherViewInspector

/// Renders the View Inspector window to PNG files in light and dark, off screen, into the folder
/// named by TETHER_RENDER_DIR. Without it, the window is still built and laid out, but nothing is
/// written.
@MainActor @Suite(.serialized) struct RenderTests {
    var folder: URL? {
        ProcessInfo.processInfo.environment["TETHER_RENDER_DIR"].map { URL(fileURLWithPath: $0, isDirectory: true) }
    }

    /// A titled window that is never ordered in, with the inspector as its content.
    func window(for model: ViewInspectorModel, size: NSSize, dark: Bool) -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: size),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered,
            defer: false)
        window.isReleasedWhenClosed = false
        window.toolbarStyle = .unified
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        let hosting = NSHostingController(rootView: ViewInspectorView(model: model))
        hosting.sceneBridgingOptions = [.title, .toolbars]
        window.contentViewController = hosting
        window.setContentSize(size)
        window.layoutIfNeeded()
        return window
    }

    /// The whole window, title bar included. `cacheDisplay` leaves out what Core Animation draws
    /// and what glass draws, so the sidebar and inspector panes are drawn again from their content
    /// on a window background, and each canvas over its place.
    func png(of window: NSWindow) -> Data? {
        guard let frameView = window.contentView?.superview, let appearance = window.appearance else { return nil }
        frameView.layoutSubtreeIfNeeded()
        frameView.displayIfNeeded()
        guard let rep = frameView.bitmapImageRepForCachingDisplay(in: frameView.bounds) else { return nil }
        let scale = rep.size.width > 0 ? CGFloat(rep.pixelsWide) / rep.size.width : 2
        appearance.performAsCurrentDrawingAppearance {
            frameView.cacheDisplay(in: frameView.bounds, to: rep)
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
            // The outline's rows, which glass leaves out, on a plain background.
            for table in views(of: NSTableView.self, in: frameView) {
                guard let scrollView = table.enclosingScrollView else { continue }
                let insets = scrollView.contentInsets
                var area = scrollView.convert(scrollView.bounds, to: frameView)
                area.origin.y += insets.bottom
                area.size.height -= insets.top + insets.bottom
                area = area.intersection(window.contentLayoutRect)
                guard !area.isEmpty else { continue }
                NSGraphicsContext.saveGraphicsState()
                area.clip()
                NSColor.windowBackgroundColor.setFill()
                area.fill()
                draw(table, rect: scrollView.documentVisibleRect, in: frameView)
                NSGraphicsContext.restoreGraphicsState()
            }
            for canvas in views(of: LayerCanvasView.self, in: frameView) {
                guard let image = canvas.renderedImage(scale: scale) else { continue }
                let rect = canvas.convert(canvas.bounds, to: frameView)
                NSImage(cgImage: image, size: rect.size).draw(in: rect)
            }
            NSGraphicsContext.restoreGraphicsState()
        }
        return rep.representation(using: .png, properties: [:])
    }

    /// Draws `view` (or the part of it in `rect`) at its place in `frameView`, into the current
    /// context.
    func draw(_ view: NSView, rect: NSRect? = nil, in frameView: NSView) {
        let rect = rect ?? view.bounds
        guard rect.width > 0, rect.height > 0, let rep = view.bitmapImageRepForCachingDisplay(in: rect) else { return }
        view.cacheDisplay(in: rect, to: rep)
        let image = NSImage(size: rect.size)
        image.addRepresentation(rep)
        image.draw(in: view.convert(rect, to: frameView))
    }

    func views<T: NSView>(of type: T.Type, in view: NSView) -> [T] {
        if let match = view as? T { return [match] }
        return view.subviews.flatMap { views(of: type, in: $0) }
    }

    func canvases(in view: NSView) -> [LayerCanvasView] { views(of: LayerCanvasView.self, in: view) }

    func demoModel() async -> ViewInspectorModel {
        let model = ViewInspectorModel(source: ViewSnapshot.demoSource, deviceName: "iPhone 17 Pro")
        model.animatesCamera = false
        await model.load()
        return model
    }

    /// Lets SwiftUI and the canvas settle: layout, the canvas's size report, and fitting.
    func settle() async throws {
        for _ in 0..<6 {
            try await Task.sleep(for: .milliseconds(60))
        }
    }

    /// The demo at the window's default size and at its smallest, in 3D and 2D, light and dark.
    @Test(arguments: [NSSize(width: 1100, height: 700), NSSize(width: 800, height: 480)])
    func inspectorWindow(size: NSSize) async throws {
        for dark in [false, true] {
            for mode in ViewInspectorModel.CanvasMode.allCases {
                let model = await demoModel()
                model.mode = mode
                let label = try #require(model.snapshot?.nodes.first { $0.className == "UILabel" && $0.subtitle == "Release checklist" })
                model.select(label.id)
                let window = window(for: model, size: size, dark: dark)
                await waitUntil {
                    model.canvasSize.width > 0
                        && canvases(in: window.contentView!.superview!).first?.content.items.count == model.scene.count
                }
                // The canvas was laid out and fitted.
                #expect(model.canvasSize.width > 0)
                let canvas = try #require(canvases(in: window.contentView!.superview!).first)
                #expect(canvas.content.items.count == model.scene.count)
                guard let folder else { continue }
                try await settle()
                let data = try #require(png(of: window))
                let name = "view-inspector-\(mode == .threeD ? "3d" : "2d")-\(Int(size.width))x\(Int(size.height))-\(dark ? "dark" : "light")"
                try data.write(to: folder.appending(path: "\(name).png"))
            }
        }
    }

    @Test func narrowedAndFiltered() async throws {
        let model = await demoModel()
        let collection = try #require(model.snapshot?.nodes.first { $0.className == "UICollectionView" })
        model.focus(on: collection.id)
        model.filterText = "label"
        model.showsHiddenViews = true
        let cell = try #require(model.snapshot?.nodes.first { $0.subtitle == "App ideas" && $0.className == "UILabel" })
        model.select(cell.id)
        let window = window(for: model, size: NSSize(width: 1280, height: 800), dark: false)
        try await settle()
        guard let folder else { return }
        let data = try #require(png(of: window))
        try data.write(to: folder.appending(path: "view-inspector-focused-light.png"))
    }

    /// Measuring with Option from a selected label to the cell around it, in 3D and 2D.
    @Test func measuring() async throws {
        for mode in ViewInspectorModel.CanvasMode.allCases {
            let model = await demoModel()
            model.mode = mode
            let label = try #require(model.snapshot?.nodes.first { $0.className == "UILabel" && $0.subtitle == "Release checklist" })
            let cell = try #require(model.snapshot?.ancestors(of: label.id).first { $0.className.contains("Cell") })
            model.select(label.id)
            model.expandedIDs.formUnion(model.snapshot?.ancestors(of: label.id).map(\.id) ?? [])
            let window = window(for: model, size: NSSize(width: 1100, height: 700), dark: true)
            await waitUntil {
                model.canvasSize.width > 0 && !canvases(in: window.contentView!.superview!).isEmpty
            }
            let canvas = try #require(canvases(in: window.contentView!.superview!).first)
            model.hoveredID = cell.id
            await waitUntil { canvas.hoveredID == cell.id }
            canvas.setOptionHeld(true)
            #expect(canvas.measurement != nil)
            #expect(!canvas.measurementLabels.isEmpty)
            guard let folder else { continue }
            try await settle()
            let data = try #require(png(of: window))
            try data.write(to: folder.appending(path: "view-inspector-measure-\(mode == .threeD ? "3d" : "2d")-dark.png"))
        }
    }

    /// An app without LookinServer: its accessibility elements, with the note above the canvas,
    /// at the default size and at the narrowest the window goes.
    @Test func accessibilityElements() async throws {
        let sizes: [(String, NSSize, Bool)] = [
            ("default-dark", ViewInspectorView.Layout.defaultWindow, true),
            ("default-light", ViewInspectorView.Layout.defaultWindow, false),
            ("narrowest-light", NSSize(width: ViewInspectorView.Layout.minimumWindow.width, height: 520), false),
        ]
        for (name, size, dark) in sizes {
            let elements = ElementSnapshotSource(
                deviceName: "Test iPhone", noteForApp: { ProbeRelauncher.note(for: $0, canRelaunch: true) },
                elements: { ElementSample.root }, screenshot: { ElementSample.screenshot },
                foregroundApp: { ForegroundApp(name: "Notes Demo", bundleIdentifier: "com.example.Notes") })
            let source = SnapshotSourceChain([
                LookinSnapshotSource(service: FakeLookinService(), device: simulator, deviceName: "Test iPhone"), elements,
            ])
            let model = ViewInspectorModel(source: source, deviceName: "Test iPhone")
            model.animatesCamera = false
            await model.load()
            model.showElementsInstead()
            let button = try #require(model.snapshot?.nodes.first { $0.subtitle == "Open" })
            model.select(button.id)
            let window = window(for: model, size: size, dark: dark)
            await waitUntil { model.canvasSize.width > 0 }
            #expect(model.note != nil)
            #expect(model.canvasSize.width > 0)
            guard let folder else { continue }
            try await settle()
            let data = try #require(png(of: window))
            try data.write(to: folder.appending(path: "view-inspector-elements-\(name).png"))
        }
    }

    /// The demo's Open button with its Constraints sections, one constraint drawn on the
    /// canvas: turned in 3D (light and dark), and flat in 2D.
    @Test func constraints() async throws {
        for (name, mode, dark) in [
            ("3d-light", ViewInspectorModel.CanvasMode.threeD, false), ("3d-dark", .threeD, true), ("2d-light", .twoD, false),
        ] {
            let model = await demoModel()
            model.mode = mode
            let button = try #require(model.snapshot?.nodes.first { $0.className == "UIButton" && $0.subtitle == "Open" })
            model.select(button.id)
            await waitUntil { if case .loaded = model.details { true } else { false } }
            guard case .loaded(let sections) = model.details else { continue }
            // content.trailing = button.trailing + 16
            let row = try #require(sections.first { $0.id == "constraints-horizontal" }?.rows.first)
            model.toggleConstraint(row.id)
            // Tall enough for the inspector to reach the Constraints sections.
            let window = window(for: model, size: NSSize(width: 1100, height: 1000), dark: dark)
            await waitUntil {
                if let canvas = canvases(in: window.contentView!.superview!).first {
                    canvas.constraint == row.constraint
                } else {
                    false
                }
            }
            let canvas = try #require(canvases(in: window.contentView!.superview!).first)
            #expect(canvas.constraint == row.constraint)
            guard let folder else { continue }
            try await settle()
            let data = try #require(png(of: window))
            try data.write(to: folder.appending(path: "view-inspector-constraints-\(name).png"))
        }
    }

    @Test func states() async throws {
        let empty = FakeLookinService()
        let background = FakeLookinService()
        var app = Sample.app
        app.isInBackground = true
        background.add(app, windows: Sample.windows())
        let failing = Sample.service()
        failing.fail(with: .timedOut("the hierarchy request"))
        let cases: [(String, FakeLookinService)] = [("no-app", empty), ("background", background), ("error", failing)]
        for (name, service) in cases {
            let source = LookinSnapshotSource(service: service, device: simulator, deviceName: "iPhone 17 Pro")
            let model = ViewInspectorModel(source: source, deviceName: "iPhone 17 Pro")
            await model.load()
            switch (name, model.state) {
            case ("no-app", .noTarget), ("background", .inBackground), ("error", .failed): break
            default: Issue.record("unexpected state for \(name): \(model.state)")
            }
            let window = window(for: model, size: NSSize(width: 1100, height: 640), dark: name == "background")
            guard let folder else { continue }
            try await settle()
            let data = try #require(png(of: window))
            try data.write(to: folder.appending(path: "view-inspector-\(name)-\(name == "background" ? "dark" : "light").png"))
        }
    }
}
