import AppKit
import CoreGraphics
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
@testable import Tether

@Suite("Visual review")
@MainActor
struct ReviewTests {
    private static func makeImage(width: Int = 80, height: Int = 160) -> CGImage {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let ctx = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        )!
        ctx.setFillColor(red: 0.12, green: 0.14, blue: 0.18, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        return ctx.makeImage()!
    }

    private static func sampleScreen() -> CapturedReviewScreen {
        CapturedReviewScreen(
            index: 1,
            title: "Lakeside",
            bundleId: "com.example.Lakeside",
            size: CGSize(width: 402, height: 874),
            scale: 2,
            image: makeImage(),
            pngData: Data([0x89, 0x50, 0x4E, 0x47]),
            elements: [
                ReviewElementAnchor(
                    reference: "@e1",
                    role: "Group",
                    label: "Page",
                    enabled: true,
                    frame: ReviewRect(x: 0, y: 0, width: 402, height: 874)
                ),
                ReviewElementAnchor(
                    reference: "@e2",
                    role: "StaticText",
                    label: "Total, $384",
                    identifier: "total",
                    enabled: true,
                    frame: ReviewRect(x: 20, y: 700, width: 362, height: 26)
                ),
                ReviewElementAnchor(
                    reference: "@e3",
                    role: "Button",
                    label: "Reserve",
                    identifier: "reserve",
                    enabled: true,
                    frame: ReviewRect(x: 20, y: 742, width: 362, height: 52)
                ),
            ]
        )
    }

    @Test func sessionSnapsElementsGroupsMultiRegionAndRenumbersOnDelete() {
        let session = ReviewSessionModel(
            deviceID: DeviceID("SIM-1"),
            deviceName: "iPhone 17 Pro",
            deviceKind: "simulator"
        )
        session.appendScreen(Self.sampleScreen())

        // Point inside Reserve skips the full-screen wrapper @e1 and snaps to @e3.
        let hit = session.element(at: CGPoint(x: 100, y: 760))
        #expect(hit?.reference == "@e3")

        let n1 = session.addShape(.rect(frame: ReviewRect(x: 18, y: 698, width: 366, height: 30), color: "#ff3b30"))
        #expect(n1.number == 1)
        #expect(n1.elements.compactMap(\.reference) == ["@e2"])

        // Add a second region onto note #1 instead of creating note #2.
        session.addingShapeToNoteID = n1.id
        let appended = session.addShape(.rect(frame: ReviewRect(x: 18, y: 740, width: 366, height: 56), color: "#ff3b30"))
        #expect(appended.id == n1.id)
        #expect(session.notes.count == 1)
        #expect(session.notes[0].shapes.count == 2)
        #expect(Set(session.notes[0].elements.compactMap(\.reference)) == Set(["@e2", "@e3"]))

        // Create note #2 and note #3 linked to #2, then delete #1 -> #2 becomes #1 and #3 links to #1.
        let n2 = session.addShape(.arrow(from: ReviewPoint(x: 10, y: 10), to: ReviewPoint(x: 50, y: 760), color: "#ff3b30"))
        let n3 = session.addShape(.text(at: ReviewPoint(x: 50, y: 710), text: "Same spacing", color: "#ff3b30"))
        session.toggleLink(from: n3.id, to: n2.number)
        #expect(session.notes[2].linkedNotes == [2])

        session.deleteNote(n1.id)
        #expect(session.notes.map(\.number) == [1, 2])
        #expect(session.notes[1].linkedNotes == [1])

        // Undo restores all 3 notes.
        session.undo()
        #expect(session.notes.count == 3)
        #expect(session.notes[2].linkedNotes == [2])
    }

    @Test func textCalloutSyncsTextAndShortcutsSelectEditDeleteUndoAndSwitchTools() {
        let session = ReviewSessionModel(
            deviceID: DeviceID("SIM-1"),
            deviceName: "iPhone 17 Pro",
            deviceKind: "simulator"
        )
        session.appendScreen(Self.sampleScreen())

        // Switch tools via single-key shortcuts.
        #expect(session.handleShortcut(characters: "t", keyCode: 17, modifiers: []))
        #expect(session.tool == .text)
        #expect(session.handleShortcut(characters: "v", keyCode: 9, modifiers: []))
        #expect(session.tool == .select)
        #expect(session.handleShortcut(characters: "a", keyCode: 0, modifiers: []))
        #expect(session.tool == .arrow)
        #expect(session.handleShortcut(characters: "d", keyCode: 2, modifiers: []))
        #expect(session.tool == .freehand)
        #expect(session.handleShortcut(characters: "r", keyCode: 15, modifiers: []))
        #expect(session.tool == .rect)
        #expect(session.handleShortcut(characters: "s", keyCode: 1, modifiers: []))
        #expect(session.snapToElements == false)

        // Add a Text Callout note and verify updateNote syncs shape.text + pill hit-testing works.
        let note = session.addShape(.text(at: ReviewPoint(x: 40, y: 200), text: "", color: "#ff3b30"), openEditor: true)
        session.updateNote(note.id) { $0.text = "Align with header" }
        if case .text(_, let shapeText, _) = session.notes[0].shapes[0] {
            #expect(shapeText == "Align with header")
        } else {
            Issue.record("Expected text shape")
        }
        #expect(session.hitTestNote(at: CGPoint(x: 110, y: 210))?.id == note.id)

        // While editing text, Delete and tool keys are NOT stolen.
        #expect(!session.handleShortcut(characters: nil, keyCode: 51, modifiers: [], isEditingTextField: true))
        #expect(!session.handleShortcut(characters: "r", keyCode: 15, modifiers: [], isEditingTextField: true))
        #expect(session.notes.count == 1)

        // Escape closes editor while keeping the note selected.
        #expect(session.handleShortcut(characters: nil, keyCode: 53, modifiers: [], isEditingTextField: true))
        #expect(session.editingNoteID == nil)
        #expect(session.selectedNoteID == note.id)

        // Return re-opens editor on selected note, then ⌘Return closes it.
        #expect(session.handleShortcut(characters: nil, keyCode: 36, modifiers: []))
        #expect(session.editingNoteID == note.id)
        #expect(session.handleShortcut(characters: nil, keyCode: 36, modifiers: [.command], isEditingTextField: true))
        #expect(session.editingNoteID == nil)

        // Selecting another note with openEditor: false closes the previous note's inline editor.
        let second = session.addShape(.rect(frame: ReviewRect(x: 10, y: 10, width: 40, height: 20), color: "#ff3b30"), openEditor: true)
        #expect(session.editingNoteID == second.id)
        session.selectNote(note.id, openEditor: false)
        #expect(session.selectedNoteID == note.id)
        #expect(session.editingNoteID == nil)
        session.deleteNote(second.id)

        // Delete removes the selected note; ⌘Z brings it back.
        #expect(session.handleShortcut(characters: nil, keyCode: 51, modifiers: []))
        #expect(session.notes.isEmpty)
        #expect(session.handleShortcut(characters: "z", keyCode: 6, modifiers: [.command]))
        #expect(session.notes.count == 1)

        // Escape clears selection, then a second Escape exits review mode.
        session.selectNote(session.notes[0].id, openEditor: false)
        var exited = false
        #expect(session.handleShortcut(characters: nil, keyCode: 53, modifiers: [], onExit: { exited = true }))
        #expect(session.selectedNoteID == nil)
        #expect(!exited)
        #expect(session.handleShortcut(characters: nil, keyCode: 53, modifiers: [], onExit: { exited = true }))
        #expect(exited)
    }

    @Test func reviewCenterHandlesApproveSubmitDeclineAndCopyPrompt() async throws {
        let clipboard = MemoryClipboard()
        let service = InMemoryReviewService()
        let center = ReviewCenter(service: service, clipboard: clipboard)
        let deviceID = DeviceID("DEV-1")

        // 1. Agent asks for review -> person approves with no notes.
        let req1 = ReviewRequest(
            id: "req-approve",
            client: AgentClient(name: "Claude Code", version: "1.0"),
            deviceID: deviceID,
            deviceName: "iPhone 17 Pro",
            message: "Check booking screen"
        )
        let outcome1Task = Task { await center.requestReview(req1) }
        try await Task.sleep(for: .milliseconds(20))
        #expect(center.pendingRequest(for: deviceID)?.id == "req-approve")
        center.approve(deviceID: deviceID)
        let outcome1 = await outcome1Task.value
        #expect(outcome1 == .approved)
        #expect(center.pendingRequests.isEmpty)

        // 2. Agent asks for review -> person submits a review with one note.
        let req2 = ReviewRequest(
            id: "req-submit",
            client: AgentClient(name: "Claude Code", version: "1.0"),
            deviceID: deviceID,
            deviceName: "iPhone 17 Pro",
            message: "Check Reserve button"
        )
        let outcome2Task = Task { await center.requestReview(req2) }
        try await Task.sleep(for: .milliseconds(20))

        let device = DeviceDescriptor(
            id: deviceID,
            name: "iPhone 17 Pro",
            kind: .simulator,
            platform: .iOS,
            osVersion: "26.0",
            modelName: "iPhone 17 Pro",
            state: .booted,
            backendID: "fake"
        )
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [device])])
        await registry.start()
        let mirror = MirrorModel(device: device, registry: registry)
        mirror.connect()
        try await Task.sleep(for: .milliseconds(60))

        await center.startReview(for: mirror, request: req2)
        let session = try #require(center.session(for: deviceID))
        let note = session.addShape(.rect(frame: ReviewRect(x: 20, y: 740, width: 360, height: 52), color: "#ff3b30"))
        session.updateNote(note.id) {
            $0.kind = .bug
            $0.text = "Put price on button"
        }

        let saved = try #require(await center.submit(deviceID: deviceID, mirror: mirror))
        let outcome2 = await outcome2Task.value
        #expect(outcome2 == .submitted(reviewID: saved.id))
        #expect(center.session(for: deviceID) == nil)
        #expect(center.selectedReview(for: deviceID)?.id == saved.id)

        // Copy as prompt writes Markdown to the injected memory clipboard (never Mac pasteboard).
        await center.copyAsPrompt(reviewID: saved.id)
        #expect(clipboard.text?.contains("Put price on button") == true)

        // Accept and reopen update status cleanly.
        await center.acceptNote(reviewID: saved.id, note: 1, deviceID: deviceID)
        #expect(center.selectedReview(for: deviceID)?.notes.first?.status == .accepted)
        await center.reopenNote(reviewID: saved.id, note: 1, comment: "Still clipped", deviceID: deviceID)
        #expect(center.selectedReview(for: deviceID)?.notes.first?.status == .open)

        // 3. Edit saved review in-place: restores screens & notes onto the canvas, updates r1
        // without creating a duplicate r2, and clearing selection stays on the master list across reloads.
        let reopened = try #require(center.selectedReview(for: deviceID))
        #expect(center.editSavedReview(reopened, for: deviceID, initialNoteNumber: 1))
        let editSession = try #require(center.session(for: deviceID))
        #expect(editSession.editingReviewID == saved.id)
        #expect(editSession.screens.count == reopened.screens.count)
        #expect(editSession.notes.count == 1)
        #expect(editSession.editingNoteID == editSession.notes[0].id)

        editSession.updateNote(editSession.notes[0].id) { $0.text = "Put price + badge on button" }
        _ = editSession.addShape(.text(at: ReviewPoint(x: 40, y: 120), text: "Align title", color: "#0a84ff"))

        let updated = try #require(await center.submit(deviceID: deviceID, mirror: mirror))
        #expect(updated.id == saved.id)
        #expect(updated.notes.count == 2)
        #expect(updated.notes[0].text == "Put price + badge on button")
        #expect(center.reviews(for: deviceID).count == 1)
        #expect(center.reviews(for: deviceID).first?.previewText == "Put price + badge on button")

        // Navigating back to the Reviews master list survives reloadSavedReviews().
        center.clearSelectedReview(for: deviceID)
        #expect(center.selectedReview(for: deviceID) == nil)
        await center.reloadSavedReviews()
        #expect(center.selectedReview(for: deviceID) == nil)
        #expect(center.reviews(for: deviceID).count == 1)
    }

    @Test func reviewAgentBannerRendersOffscreen() {
        let banner = ReviewAgentBanner(
            request: ReviewRequest(
                client: AgentClient(name: "Claude Code", version: "1.0"),
                deviceID: DeviceID("DEV-1"),
                deviceName: "iPhone 17 Pro",
                message: "Moved Total under the dates. Please check the booking screen."
            ),
            noteCount: 2,
            isSubmitting: false,
            onApprove: {},
            onSend: {},
            onDecline: {},
            onStartAnnotating: nil
        )
        let host = NSHostingView(rootView: banner.padding())
        host.frame = CGRect(x: 0, y: 0, width: 580, height: 80)
        host.layoutSubtreeIfNeeded()
        #expect(host.fittingSize.width > 0)
        #expect(host.fittingSize.height > 0)
    }
}
