import AppKit
import CoreGraphics
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspectorTesting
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

    @Test func sessionSnapsElementsGroupsMultiRegionAndRenumbersOnDelete() throws {
        let session = ReviewSessionModel(
            deviceID: DeviceID("SIM-1"),
            deviceName: "iPhone 17 Pro",
            deviceKind: "simulator"
        )
        session.appendScreen(Self.sampleScreen())

        // Point inside Reserve skips the full-screen wrapper @e1 and snaps to @e3.
        let hit = session.element(at: CGPoint(x: 100, y: 760))
        #expect(hit?.reference == "@e3")

        let n1 = try #require(session.addShape(.rect(frame: ReviewRect(x: 18, y: 698, width: 366, height: 30), color: "#ff3b30")))
        #expect(n1.number == 1)
        #expect(n1.elements.compactMap(\.reference) == ["@e2"])

        // Add a second region onto note #1 instead of creating note #2.
        session.addingShapeToNoteID = n1.id
        let appended = try #require(session.addShape(.rect(frame: ReviewRect(x: 18, y: 740, width: 366, height: 56), color: "#ff3b30")))
        #expect(appended.id == n1.id)
        #expect(session.notes.count == 1)
        #expect(session.notes[0].shapes.count == 2)
        #expect(Set(session.notes[0].elements.compactMap(\.reference)) == Set(["@e2", "@e3"]))

        // Create note #2 and note #3 linked to #2, then delete #1 -> #2 becomes #1 and #3 links to #1.
        let n2 = try #require(session.addShape(.arrow(from: ReviewPoint(x: 10, y: 10), to: ReviewPoint(x: 50, y: 760), color: "#ff3b30")))
        let n3 = try #require(session.addShape(.text(at: ReviewPoint(x: 50, y: 710), text: "Same spacing", color: "#ff3b30")))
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

    @Test func textCalloutSyncsTextAndShortcutsSelectEditDeleteUndoAndSwitchTools() throws {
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
        let note = try #require(session.addShape(.text(at: ReviewPoint(x: 40, y: 200), text: "", color: "#ff3b30"), openEditor: true))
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
        let second = try #require(session.addShape(.rect(frame: ReviewRect(x: 10, y: 10, width: 40, height: 20), color: "#ff3b30"), openEditor: true))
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
        center.answer(req1, in: nil, approved: true)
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
        let note = try #require(session.addShape(.rect(frame: ReviewRect(x: 20, y: 740, width: 360, height: 52), color: "#ff3b30")))
        session.updateNote(note.id) {
            $0.kind = .bug
            $0.text = "Put price on button"
        }

        let saved = try #require(await center.submit(session.submission, mirror: mirror))
        let outcome2 = await outcome2Task.value
        #expect(outcome2 == .submitted(reviewID: saved.id))
        #expect(center.session(for: deviceID) == nil)
        #expect(center.selectedReview(for: deviceID)?.id == saved.id)

        // Copy as prompt writes Markdown to the injected memory clipboard (never Mac pasteboard).
        await center.copyAsPrompt(version: saved.version)
        #expect(clipboard.text?.contains("Put price on button") == true)

        // Accept and reopen update status cleanly.
        await center.acceptNote(version: saved.version, note: 1, deviceID: deviceID)
        #expect(center.selectedReview(for: deviceID)?.notes.first?.status == .accepted)
        let accepted = try #require(center.selectedReview(for: deviceID))
        #expect(accepted.version != saved.version)
        await center.reopenNote(version: saved.version, note: 1, comment: "Old comment", deviceID: deviceID)
        await center.deleteSavedReview(saved.version, deviceID: deviceID)
        #expect(center.selectedReview(for: deviceID) == accepted)
        await center.reopenNote(version: accepted.version, note: 1, comment: "Still clipped", deviceID: deviceID)
        #expect(center.selectedReview(for: deviceID)?.notes.first?.status == .open)

        // 3. Edit saved review in-place: restores screens & notes onto the canvas, updates r1
        // without creating a duplicate r2, and clearing selection stays on the master list across reloads.
        let reopened = try #require(center.selectedReview(for: deviceID))
        #expect(!center.editSavedReview(reopened, for: "DIFFERENT-DEVICE"))
        #expect(!center.isReviewing("DIFFERENT-DEVICE"))
        #expect(center.editSavedReview(reopened, for: deviceID, initialNoteNumber: 1))
        let editSession = try #require(center.session(for: deviceID))
        #expect(editSession.editingReviewID == saved.id)
        #expect(editSession.screens.count == reopened.screens.count)
        #expect(editSession.notes.count == 1)
        #expect(editSession.editingNoteID == editSession.notes[0].id)

        editSession.updateNote(editSession.notes[0].id) { $0.text = "Put price + badge on button" }
        _ = editSession.addShape(.text(at: ReviewPoint(x: 40, y: 120), text: "Align title", color: "#0a84ff"))

        let updated = try #require(await center.submit(editSession.submission, mirror: mirror))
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

    private static func lakesidePhone(_ id: String, kind: DeviceKind = .simulator) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id),
            name: "iPhone 17 Pro",
            kind: kind,
            platform: .iOS,
            osVersion: "26.0",
            modelName: "iPhone 17 Pro",
            state: .booted,
            backendID: "fake"
        )
    }

    private static func connectedMirror(_ device: DeviceDescriptor) async throws -> MirrorModel {
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [device])])
        await registry.start()
        let mirror = MirrorModel(device: device, registry: registry)
        mirror.connect()
        try await Task.sleep(for: .milliseconds(60))
        return mirror
    }

    /// A device list model over a fake backend, wired to discard the review center's sessions.
    private static func listModel(
        listing devices: [DeviceDescriptor], center: ReviewCenter
    ) async -> (list: DeviceListModel, backend: FakeBackend) {
        let backend = FakeBackend(devices: devices)
        let list = DeviceListModel(registry: DeviceRegistry(backends: [backend]), store: nil)
        list.onDevicesVanished = { center.discardSessions(of: $0) }
        await list.reload()
        return (list, backend)
    }

    @Test func aSimulatorThatTwoListingsInARowDoNotShowDropsItsDraftAndOpenReview() async throws {
        let service = RecordingReviewService()
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-GONE")
        let other = Self.lakesidePhone("DEV-STAYS")
        let mirror = try await Self.connectedMirror(device)
        await center.startReview(for: mirror)
        #expect(center.isReviewing(device.id))

        let (list, backend) = await Self.listModel(listing: [device, other], center: center)
        // Another device leaving, or nothing changing, touches nothing.
        backend.setDevices([device])
        await list.reload()
        await list.finishVanishedChecks()
        #expect(center.isReviewing(device.id))
        #expect(service.discarded.isEmpty)

        backend.setDevices([other])
        await list.reload()
        await list.finishVanishedChecks()
        #expect(!center.isReviewing(device.id))
        #expect(service.discarded == [device.id])
        // A finished check is not kept.
        #expect(list.openVanishedChecks == 0)
    }

    @Test func aSimulatorListedAgainInBetweenKeepsItsDraftWhenTheListGoesShortOnceMore() async throws {
        let service = RecordingReviewService()
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-FLAP")
        let other = Self.lakesidePhone("DEV-STAYS")
        let mirror = try await Self.connectedMirror(device)
        await center.startReview(for: mirror)

        let (list, backend) = await Self.listModel(listing: [device, other], center: center)
        backend.holdListings()
        backend.setDevices([other])
        // Short: the check asks for a listing of its own, which waits here.
        list.apply([other])
        try await Task.sleep(for: .milliseconds(60))
        // The next list has the device again, so it was not missing from two in a row.
        list.apply([device, other])
        // The check's own listing is short once more.
        backend.releaseListings()
        await list.finishVanishedChecks()
        #expect(center.isReviewing(device.id))
        #expect(service.discarded.isEmpty)
        #expect(list.openVanishedChecks == 0)
    }

    @Test func aShortListFromAQuickBackendIsNotConfirmedByTheListingItCameFrom() async throws {
        let service = RecordingReviewService()
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-QUICK")
        let other = Self.lakesidePhone("DEV-STAYS")
        let mirror = try await Self.connectedMirror(device)
        await center.startReview(for: mirror)

        let quick = FakeBackend(id: "quick", devices: [device, other])
        let slow = FakeBackend(id: "slow", devices: [Self.lakesidePhone("DEV-CABLE", kind: .physical)])
        let registry = DeviceRegistry(backends: [quick, slow])
        let list = DeviceListModel(registry: registry, store: nil)
        list.onDevicesVanished = { center.discardSessions(of: $0) }
        await list.reload()

        // The quick backend's first listing leaves the device out, and the slow one is still
        // listing: that listing is under way, and holds the short answer.
        slow.holdListings()
        quick.setDevices([other])
        let underWay = Task { await registry.refresh() }
        var short = await registry.devices()
        for _ in 0..<200 where short.contains(where: { $0.id == device.id }) {
            try await Task.sleep(for: .milliseconds(10))
            short = await registry.devices()
        }
        #expect(!short.contains { $0.id == device.id })
        // The next listing has the device again.
        quick.setDevices([device, other])
        list.apply(short)
        // Let the check ask for its listing while the first one is still waiting for the slow backend.
        try await Task.sleep(for: .milliseconds(60))
        slow.releaseListings()
        _ = await underWay.value
        await list.finishVanishedChecks()
        #expect(center.isReviewing(device.id))
        #expect(service.discarded.isEmpty)
    }

    @Test func aSimulatorMissingFromOneShortListingKeepsItsDraft() async throws {
        let service = RecordingReviewService()
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-LATE")
        let other = Self.lakesidePhone("DEV-STAYS")
        let mirror = try await Self.connectedMirror(device)
        await center.startReview(for: mirror)

        let (list, _) = await Self.listModel(listing: [device, other], center: center)
        // One backend came up short for a moment: this list lacks the device, the backend
        // still has it when asked again.
        list.apply([other])
        await list.finishVanishedChecks()
        #expect(center.isReviewing(device.id))
        #expect(service.discarded.isEmpty)
    }

    @Test func aPhysicalDeviceThatDropsOffTheListKeepsItsDraft() async throws {
        let service = RecordingReviewService()
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-CABLE", kind: .physical)
        let other = Self.lakesidePhone("DEV-STAYS")
        let mirror = try await Self.connectedMirror(device)
        await center.startReview(for: mirror)

        let (list, backend) = await Self.listModel(listing: [device, other], center: center)
        // Unplugged, and gone from every listing: the person may plug it back in.
        backend.setDevices([other])
        await list.reload()
        await list.finishVanishedChecks()
        #expect(center.isReviewing(device.id))
        #expect(service.discarded.isEmpty)
    }

    @Test func aRetryAfterFailedConfirmationCanStillRetireTheOriginalDraft() async throws {
        let service = RecordingReviewService()
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-RETRY")
        let mirror = try await Self.connectedMirror(device)
        await center.startReview(for: mirror)
        let (list, backend) = await Self.listModel(listing: [device], center: center)
        backend.setDevices([])
        await list.reload()
        backend.failListings(true)
        await list.finishVanishedChecks()
        #expect(center.isReviewing(device.id))
        backend.failListings(false)
        await list.reload()
        await list.finishVanishedChecks()
        #expect(!center.isReviewing(device.id))
        #expect(service.discarded == [device.id])
    }

    @Test(arguments: [0, 2])
    func aReplacementEmulatorDoesNotKeepItsPredecessorsDraft(unidentifiedListings: Int) async throws {
        let service = RecordingReviewService()
        let center = ReviewCenter(service: service)
        var device = Self.lakesidePhone("DEV-REUSED", kind: .emulator)
        device.platform = .android
        device.emulatorGeneration = "original"
        let mirror = try await Self.connectedMirror(device)
        await center.startReview(for: mirror)
        let (list, backend) = await Self.listModel(listing: [device], center: center)
        let session = try #require(center.session(for: device.id))
        #expect(session.buildDraft().deviceGeneration == "original")
        device.name = "Renamed phone"
        backend.setDevices([device])
        await list.reload()
        #expect(center.isReviewing(device.id))
        for _ in 0..<unidentifiedListings {
            // A console announcement without an AVD folder cannot prove replacement.
            device.emulatorGeneration = nil
            backend.setDevices([device])
            await list.reload()
            #expect(center.isReviewing(device.id))
            #expect(service.discarded.isEmpty)
        }
        device.emulatorGeneration = "replacement"
        backend.setDevices([device])
        await list.reload()
        #expect(!center.isReviewing(device.id))
        #expect(service.discarded == [device.id])
    }

    @Test func anUnavailableConfirmationKeepsTheDraftUntilTheNextListing() async throws {
        let service = RecordingReviewService()
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-RECOVER")
        let mirror = try await Self.connectedMirror(device)
        await center.startReview(for: mirror)
        let (list, backend) = await Self.listModel(listing: [device], center: center)

        // The registry already has a short snapshot. A failed refresh cannot confirm it.
        backend.setDevices([])
        await list.reload()
        backend.failListings(true)
        await list.finishVanishedChecks()
        #expect(center.isReviewing(device.id))
        #expect(service.discarded.isEmpty)
        backend.failListings(false)
        backend.setDevices([device])
        await list.reload()
        #expect(center.isReviewing(device.id))

        backend.setDevices([])
        await list.reload()
        await list.finishVanishedChecks()
        #expect(!center.isReviewing(device.id))
        #expect(service.discarded == [device.id])
    }

    @Test(arguments: [false, true])
    func aNewRequestCannotInheritASubmissionInFlight(withdrawOriginal: Bool) async throws {
        let gate = AsyncStream<Void>.makeStream()
        defer { gate.continuation.finish() }
        let service = RecordingReviewService(saveGate: gate.stream)
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-SUBMIT")
        let mirror = try await Self.connectedMirror(device)
        func request(_ name: String) -> ReviewRequest {
            ReviewRequest(client: AgentClient(name: name), deviceID: device.id, deviceName: device.name, message: name)
        }
        let original = request("First")
        let later = request("Second")
        let firstAnswer = Task { await center.requestReview(original) }
        defer { firstAnswer.cancel() }
        for _ in 0..<200 where center.pendingRequests.isEmpty { try await Task.sleep(for: .milliseconds(5)) }
        try #require(center.pendingRequest(for: device.id)?.id == original.id)
        await center.startReview(for: mirror, request: original)
        let session = try #require(center.session(for: device.id))
        session.updateNote(
            try #require(session.addShape(.rect(frame: ReviewRect(x: 20, y: 740, width: 360, height: 52), color: "#ff3b30"))).id
        ) { $0.text = "Check the price" }
        let submitting = Task { await center.submit(session.submission) }
        for _ in 0..<200 where !service.startedSaving { try await Task.sleep(for: .milliseconds(5)) }
        try #require(service.startedSaving)
        let secondAnswer = Task { await center.requestReview(later) }
        defer { secondAnswer.cancel() }
        for _ in 0..<200 where center.pendingRequests.count < 2 { try await Task.sleep(for: .milliseconds(5)) }
        try #require(center.pendingRequests.count == 2)
        await center.startReview(for: mirror, request: later)
        if withdrawOriginal {
            firstAnswer.cancel()
            #expect(await firstAnswer.value == .cancelled)
        }
        gate.continuation.finish()
        let saved = try #require(await submitting.value)
        #expect(saved.requestedBy == "First")
        #expect(saved.prompt == original.message)
        #expect(center.pendingRequests == [later])
        firstAnswer.cancel()
        if !withdrawOriginal { #expect(await firstAnswer.value == .submitted(reviewID: saved.id)) }
        secondAnswer.cancel()
        #expect(await secondAnswer.value == .cancelled)
    }

    @Test(arguments: [false, true], [false, true])
    func closingDuringPersistenceKeepsOnlyTheOriginalSubmission(retire: Bool, failSave: Bool) async throws {
        let gate = AsyncStream<Void>.makeStream()
        defer { gate.continuation.finish() }
        let service = RecordingReviewService(saveGate: gate.stream, failSave: failSave)
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-PERSIST")
        let mirror = try await Self.connectedMirror(device)
        let request = ReviewRequest(deviceID: device.id, deviceName: device.name, message: "Check")
        let answer = Task { await center.requestReview(request) }
        defer { answer.cancel() }
        try await Self.waitForReview { center.pendingRequest(for: device.id) == request }
        await center.startReview(for: mirror, request: request)
        let session = try #require(center.session(for: device.id))
        session.addShape(.text(at: ReviewPoint(x: 42, y: 70), text: "Original", color: "#ff3b30"))
        let submitting = Task { await center.submit(session.submission) }
        try await Self.waitForReview { service.startedSaving }

        center.endReview(for: device.id)
        #expect(!center.isReviewing(device.id))
        #expect(service.discarded.isEmpty)
        if retire {
            center.discardSessions(of: [device.id])
            #expect(service.discarded == [device.id])
            #expect(center.pendingRequests.isEmpty)
        }
        // A second freeze could replace the staged element references before the store takes them.
        await center.startReview(for: mirror)
        #expect(!center.isReviewing(device.id))

        gate.continuation.finish()
        let saved = await submitting.value
        #expect((saved == nil) == failSave)
        #expect(service.discarded == [device.id])
        #expect(center.selectedReview(for: device.id) == nil)
        if retire {
            #expect(await answer.value == .cancelled)
        } else if let saved {
            #expect(await answer.value == .submitted(reviewID: saved.id))
        } else {
            #expect(center.pendingRequest(for: device.id) == request)
            answer.cancel()
            #expect(await answer.value == .cancelled)
        }
        await center.startReview(for: mirror)
        let next = try #require(center.session(for: device.id))
        #expect(next !== session && next.notes.isEmpty && next.request == nil)
    }

    @Test func aReviewSavedAfterTheSessionWasReplacedStillAnswersTheAgent() async throws {
        let service = RecordingReviewService()
        service.saveDelay = .milliseconds(200)
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-REPLACED")
        let mirror = try await Self.connectedMirror(device)
        let request = ReviewRequest(
            id: "req-replaced",
            client: AgentClient(name: "Claude Code", version: "1.0"),
            deviceID: device.id,
            deviceName: device.name,
            message: "Check the screen"
        )
        let outcome = Task { await center.requestReview(request) }
        try await Task.sleep(for: .milliseconds(20))
        await center.startReview(for: mirror, request: request)
        let session = try #require(center.session(for: device.id))
        session.updateNote(
            try #require(session.addShape(.rect(frame: ReviewRect(x: 20, y: 740, width: 360, height: 52), color: "#ff3b30"))).id
        ) { $0.text = "Put price on button" }

        let submitting = Task { await center.submit(session.submission, mirror: mirror) }
        try await Task.sleep(for: .milliseconds(60))
        // The person closes the draft while it is being saved.
        center.endReview(for: device.id)
        let saved = try #require(await submitting.value)
        #expect(center.pendingRequests.isEmpty)
        outcome.cancel()
        #expect(await outcome.value == .submitted(reviewID: saved.id))
    }

    @Test func aRequestThatArrivedAfterTheSessionWasReplacedIsNotAnsweredWithTheOldReview() async throws {
        let service = RecordingReviewService()
        service.saveDelay = .milliseconds(200)
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-LATER")
        let mirror = try await Self.connectedMirror(device)
        // The person starts this review themselves: no agent asked for it.
        await center.startReview(for: mirror)
        let session = try #require(center.session(for: device.id))
        #expect(session.request == nil)
        session.updateNote(
            try #require(session.addShape(.rect(frame: ReviewRect(x: 20, y: 740, width: 360, height: 52), color: "#ff3b30"))).id
        ) { $0.text = "Put price on button" }

        let submitting = Task { await center.submit(session.submission, mirror: mirror) }
        try await Task.sleep(for: .milliseconds(60))
        // The person closes the draft while it is being saved, and an agent asks for a review.
        center.endReview(for: device.id)
        let later = ReviewRequest(
            id: "req-later",
            client: AgentClient(name: "Claude Code", version: "1.0"),
            deviceID: device.id,
            deviceName: device.name,
            message: "Check the screen again"
        )
        let outcome = Task { await center.requestReview(later) }
        try await Task.sleep(for: .milliseconds(20))
        #expect(center.pendingRequest(for: device.id)?.id == later.id)

        _ = try #require(await submitting.value)
        // The review that was saved answers nothing the agent asked after it was started.
        #expect(center.pendingRequest(for: device.id)?.id == later.id)
        outcome.cancel()
        #expect(await outcome.value == .cancelled)
    }

    private static func waitForReview(_ ready: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(10)
        while !ready(), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        try #require(ready())
    }

    @Test(arguments: [false, true])
    func pendingRequestsWaitForUnrelatedDrafts(editing: Bool) async throws {
        let center = ReviewCenter(service: RecordingReviewService())
        let device = Self.lakesidePhone("DEV-UNRELATED")
        let mirror = try await Self.connectedMirror(device)
        await center.startReview(for: mirror)
        let draft = try #require(center.session(for: device.id))
        draft.addShape(.text(at: ReviewPoint(x: 42, y: 70), text: "Original", color: "#ff3b30"))
        if editing {
            let saved = try #require(await center.submit(draft.submission))
            try #require(center.editSavedReview(saved, for: device.id))
        }
        let current = try #require(center.session(for: device.id))
        let note = try #require(current.notes.first)
        current.updateNote(note.id) { $0.text = "Unsaved" }
        let incoming = ReviewRequest(deviceID: device.id, deviceName: device.name, message: "New request")
        let answer = Task { await center.requestReview(incoming) }
        defer { answer.cancel() }
        try await Self.waitForReview { center.pendingRequests == [incoming] }
        await center.startReview(for: mirror, request: incoming)
        #expect(current.request == nil)
        #expect(center.pendingRequest(for: device.id) == nil)
        center.answer(incoming, in: current, approved: false)
        #expect(center.session(for: device.id) === current)
        #expect(center.pendingRequests == [incoming])
        #expect(current.notes.first?.text == "Unsaved")
        center.endReview(for: device.id)
        #expect(center.pendingRequest(for: device.id) == incoming)
        center.answer(incoming, in: nil, approved: true)
        answer.cancel()
        #expect(await answer.value == .approved)
    }

    @Test(arguments: [false, true])
    func aWithdrawnRequestLeavesTheNotesUnattached(duringFailedSave: Bool) async throws {
        let gate = AsyncStream<Void>.makeStream()
        defer { gate.continuation.finish() }
        let service = RecordingReviewService(saveGate: gate.stream, failSave: true)
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-WITHDRAWN")
        let mirror = try await Self.connectedMirror(device)
        let first = ReviewRequest(deviceID: device.id, deviceName: device.name, message: "First")
        let second = ReviewRequest(deviceID: device.id, deviceName: device.name, message: "Second")
        let original = Task { await center.requestReview(first) }
        defer { original.cancel() }
        try await Self.waitForReview { center.pendingRequest(for: device.id) == first }
        await center.startReview(for: mirror, request: first)
        let session = try #require(center.session(for: device.id))
        session.addShape(.text(at: ReviewPoint(x: 42, y: 70), text: "First only", color: "#ff3b30"))
        let later = Task { await center.requestReview(second) }
        defer { later.cancel() }
        try await Self.waitForReview { center.pendingRequests == [first, second] }
        let originalButton = session.submission
        let submitting = duringFailedSave ? Task { await center.submit(session.submission) } : nil
        if duringFailedSave { try await Self.waitForReview { service.startedSaving } }
        original.cancel()
        #expect(await original.value == .cancelled)
        gate.continuation.finish()
        if let submitting {
            #expect(await submitting.value == nil)
            #expect(session.errorMessage != nil)
        }
        await center.startReview(for: mirror, request: second)
        #expect(center.session(for: device.id) === session)
        #expect(center.pendingRequest(for: device.id) == nil)
        #expect(session.request == nil)
        #expect(session.buildDraft().prompt == nil)
        #expect(session.notes.first?.text == "First only")
        #expect(await center.submit(originalButton) == nil)
        #expect(center.session(for: device.id) === session)
        center.endReview(for: device.id)
        #expect(center.pendingRequest(for: device.id) == second)
        center.answer(first, in: nil, approved: true)
        #expect(center.pendingRequests == [second])
        await center.startReview(for: mirror, request: second)
        let replacement = try #require(center.session(for: device.id))
        #expect(replacement.request == second)
        #expect(replacement.notes.isEmpty)
        center.answer(second, in: nil, approved: false)
        center.closeReview(session)
        #expect(await center.submit(originalButton) == nil)
        #expect(center.session(for: device.id) === replacement)
        #expect(center.pendingRequests == [second])
        later.cancel()
        #expect(await later.value == .cancelled)
    }

    @Test func theSavingDraftRejectsFurtherEditsAndAnswers() async throws {
        let gate = AsyncStream<Void>.makeStream()
        defer { gate.continuation.finish() }
        let service = RecordingReviewService(saveGate: gate.stream)
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-SAVING")
        let mirror = try await Self.connectedMirror(device)
        let incoming = ReviewRequest(deviceID: device.id, deviceName: device.name, message: "Check")
        let answer = Task { await center.requestReview(incoming) }
        defer { answer.cancel() }
        try await Self.waitForReview { center.pendingRequest(for: device.id) == incoming }
        await center.startReview(for: mirror, request: incoming)
        let session = try #require(center.session(for: device.id))
        let note = try #require(session.addShape(.text(at: ReviewPoint(x: 42, y: 70), text: "A", color: "#ff3b30"), openEditor: false))
        let initial = session.context
        let submitting = Task { await center.submit(session.submission) }
        try await Self.waitForReview { service.startedSaving }
        #expect(session.isSubmitting)
        center.closeReview(session)
        #expect(center.session(for: device.id) === session)
        #expect(session.addShape(.text(at: ReviewPoint(x: 80, y: 80), text: "B", color: "#ff3b30")) == nil)
        #expect(!session.handleShortcut(characters: nil, keyCode: 53, modifiers: [], onExit: {
            Issue.record("A shortcut closed the saving draft")
        }))
        await center.addScreen(from: mirror, to: session)
        session.updateNote(note.id) { $0.text = "B" }
        #expect(session.notes.first?.text == "A")
        session.context.includeLogs.toggle()
        #expect(session.context == initial)
        session.appendScreen(Self.sampleScreen())
        #expect(session.screens.count == 1)
        session.handleShortcut(characters: nil, keyCode: 51, modifiers: [])
        #expect(session.notes.count == 1)
        session.deleteNote(note.id)
        #expect(session.notes.count == 1)
        session.undo()
        #expect(session.notes.first?.text == "A")
        center.answer(incoming, in: session, approved: false)
        #expect(center.pendingRequests == [incoming])
        #expect(center.session(for: device.id) === session)
        gate.continuation.finish()
        let saved = try #require(await submitting.value)
        #expect(saved.notes.first?.text == "A")
        #expect(saved.context == initial)
        answer.cancel()
        #expect(await answer.value == .submitted(reviewID: saved.id))
    }

    @Test func aRequestWithdrawnDuringTheFirstCaptureCannotAppearOnTheDraft() async throws {
        let freeze = AsyncStream<Void>.makeStream()
        defer { freeze.continuation.finish() }
        let service = RecordingReviewService(freezeGate: freeze.stream)
        let center = ReviewCenter(service: service)
        let device = Self.lakesidePhone("DEV-FREEZING")
        let mirror = try await Self.connectedMirror(device)
        let request = ReviewRequest(deviceID: device.id, deviceName: device.name, message: "Check")
        let answer = Task { await center.requestReview(request) }
        defer { answer.cancel() }
        try await Self.waitForReview { center.pendingRequest(for: device.id) == request }
        let capture = Task { await center.startReview(for: mirror, request: request) }
        try await Self.waitForReview { service.startedFreezing }
        answer.cancel()
        #expect(await answer.value == .cancelled)
        freeze.continuation.finish()
        await capture.value
        #expect(center.session(for: device.id) == nil)
        #expect(service.discarded == [device.id])
        await center.startReview(for: mirror, request: request)
        #expect(center.session(for: device.id) == nil)
    }

    @Test func aDraftWithoutAnEmulatorIdentityCannotFollowANewlyIdentifiedGuest() async throws {
        let service = RecordingReviewService()
        let center = ReviewCenter(service: service)
        var device = Self.lakesidePhone("DEV-UNKNOWN", kind: .emulator)
        device.platform = .android
        let mirror = try await Self.connectedMirror(device)
        await center.startReview(for: mirror)
        let (list, backend) = await Self.listModel(listing: [device], center: center)
        try #require(center.session(for: device.id) != nil)
        device.emulatorGeneration = "confirmed"
        backend.setDevices([device])
        await list.reload()
        #expect(!center.isReviewing(device.id))
        #expect(service.discarded == [device.id])
    }

    @Test(arguments: [Optional("original"), "replacement", nil], [true, false])
    func historyCanBeEditedWithoutCapturingAReplacement(generation: String?, addScreen: Bool) async throws {
        let service = RecordingReviewService()
        let center = ReviewCenter(service: service)
        var phone = Self.lakesidePhone("DEV-HISTORY", kind: .emulator)
        phone.platform = .android
        phone.emulatorGeneration = generation
        let mirror = try await Self.connectedMirror(phone)
        let live = try #require(mirror.session as? FakeSession)
        live.setLogs([LogEntry(date: Date(), level: .notice, process: "Demo", processID: 7, message: "Current log")])
        let network = FakeNetworkCaptureService()
        network.setRequests([NetworkRequest(
            id: 1, deviceID: phone.id, method: "GET", url: "https://example.com/current", host: "example.com"
        )], for: phone.id)
        let draft = ReviewDraft(
            deviceId: phone.id.rawValue, deviceName: phone.name, deviceKind: "emulator", deviceGeneration: "original",
            screens: [ReviewScreenDraft(size: ReviewSize(width: 80, height: 160), scale: 1, pngData: Data())],
            notes: [ReviewNoteDraft(number: 1, text: "Check the title")],
            networkSummary: "Saved request", logsSummary: "Saved log"
        )
        let review = try await service.saveReview(draft)
        try #require(center.editSavedReview(review, for: phone.id))
        let session = try #require(center.session(for: phone.id))
        session.context.includeNetwork = true
        session.context.includeLogs = true
        let note = try #require(session.notes.first)
        session.updateNote(note.id) { $0.text = "Use a shorter title" }
        let same = generation == "original"
        #expect((session.liveSession(on: mirror) != nil) == same)
        if addScreen { await center.addScreen(from: mirror, to: session) }
        let added = same && addScreen
        #expect(session.screens.count == (added ? 2 : 1))
        #expect(service.startedFreezing == added)
        let saved = try #require(await center.submit(session.submission, mirror: mirror, networkCapture: network))
        #expect(saved.deviceGeneration == "original")
        #expect(saved.notes.first?.text == "Use a shorter title")
        #expect(saved.screens.count == (added ? 2 : 1))
        if same {
            #expect(saved.networkSummary?.contains("example.com/current") == true)
            #expect(saved.logsSummary?.contains("Current log") == true)
        } else {
            #expect(saved.networkSummary == "Saved request")
            #expect(saved.logsSummary == "Saved log")
        }
    }

    @Test(arguments: [true, false])
    func aReplacementWhileFreezingDropsTheOldPictureAndReconnectsTheMirror(updateMirrorFirst: Bool) async throws {
        let gate = AsyncStream<Void>.makeStream()
        defer { gate.continuation.finish() }
        let service = RecordingReviewService(freezeGate: gate.stream)
        let center = ReviewCenter(service: service)
        var phone = Self.lakesidePhone("DEV-FREEZE", kind: .emulator)
        phone.platform = .android
        phone.emulatorGeneration = "original"
        let backend = FakeBackend(devices: [phone])
        let registry = DeviceRegistry(backends: [backend])
        await registry.refresh()
        let mirror = MirrorModel(device: phone, registry: registry)
        mirror.connect()
        try await Self.waitForReview { mirror.isConnected }
        let old = try #require(mirror.session)
        phone.name = "Renamed phone"
        mirror.update(phone)
        #expect(mirror.session === old)
        let capture = Task { await center.startReview(for: mirror) }
        try await Self.waitForReview { service.startedFreezing }
        phone.emulatorGeneration = "replacement"
        backend.setDevices([phone])
        await registry.refresh()
        if updateMirrorFirst { mirror.update(phone) }
        gate.continuation.finish()
        await capture.value
        #expect(!center.isReviewing(phone.id))
        #expect(service.discarded == [phone.id])
        if !updateMirrorFirst { mirror.update(phone) }
        try await Self.waitForReview { mirror.session?.device.emulatorGeneration == "replacement" }
        #expect(mirror.session !== old)
        await center.startReview(for: mirror)
        #expect(center.session(for: phone.id)?.deviceGeneration == "replacement")
        mirror.stopMirroring()
        phone.emulatorGeneration = "third"
        mirror.update(phone)
        #expect(mirror.phase == .stopped)
        #expect(mirror.session == nil)
    }

    @Test func anUnidentifiedEmulatorCanContributeOnlyToItsOriginalOpenDraft() async throws {
        let center = ReviewCenter(service: RecordingReviewService())
        var phone = Self.lakesidePhone("DEV-UNKNOWN-SAVED", kind: .emulator)
        phone.platform = .android
        let mirror = try await Self.connectedMirror(phone)
        await center.startReview(for: mirror)
        let draft = try #require(center.session(for: phone.id))
        let other = try await Self.connectedMirror(phone)
        await center.addScreen(from: other, to: draft)
        #expect(draft.screens.count == 1)
        await center.addScreen(from: mirror, to: draft)
        #expect(draft.screens.count == 2)
        let record = try #require(await center.submit(draft.submission, mirror: mirror))
        try #require(center.editSavedReview(record, for: phone.id))
        let edit = try #require(center.session(for: phone.id))
        #expect(edit.liveSession(on: mirror) == nil)
        await center.addScreen(from: mirror, to: edit)
        #expect(edit.screens.count == 2)
    }

    @Test func retirementWithdrawsOnlyTheDepartingGuestsUnansweredRequests() async throws {
        let center = ReviewCenter(service: RecordingReviewService())
        func request(_ id: String, _ device: String) -> ReviewRequest {
            ReviewRequest(id: id, client: nil, deviceID: DeviceID(device), deviceName: device, message: "Check the title")
        }
        let first = request("first", "Phone")
        let second = request("second", "Phone")
        let other = request("other", "Tablet")
        let tasks = [first, second, other].map { request in Task { await center.requestReview(request) } }
        defer { for task in tasks { task.cancel() } }
        try await Self.waitForReview { center.pendingRequests.count == 3 }
        center.discardSessions(of: [first.deviceID])
        #expect(center.pendingRequests == [other])
        center.answer(first, in: nil, approved: true)
        center.answer(second, in: nil, approved: false)
        center.answer(other, in: nil, approved: true)
        for task in tasks { task.cancel() }
        #expect(await tasks[0].value == .cancelled)
        #expect(await tasks[1].value == .cancelled)
        #expect(await tasks[2].value == .approved)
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

/// An in-memory review service that records the drafts it was told to discard and can save slowly.
private final class RecordingReviewService: ReviewService, @unchecked Sendable {
    private let base = InMemoryReviewService()
    private let lock = NSLock()
    private var discardedIDs: [DeviceID] = []
    private var delay: Duration = .zero

    private let saveGate: AsyncStream<Void>?
    private let failSave: Bool
    private let freezeGate: AsyncStream<Void>?
    private var freezing = false
    var startedFreezing: Bool { lock.withLock { freezing } }
    private var saving = false
    var startedSaving: Bool { lock.withLock { saving } }

    init(saveGate: AsyncStream<Void>? = nil, failSave: Bool = false, freezeGate: AsyncStream<Void>? = nil) {
        self.saveGate = saveGate
        self.failSave = failSave
        self.freezeGate = freezeGate
    }

    var discarded: [DeviceID] { lock.withLock { discardedIDs } }
    var saveDelay: Duration {
        get { lock.withLock { delay } }
        set { lock.withLock { delay = newValue } }
    }

    var reviewsFolder: URL { base.reviewsFolder }

    func listReviews(deviceID: DeviceID?, openOnly: Bool, limit: Int) async -> [ReviewSummaryRecord] {
        await base.listReviews(deviceID: deviceID, openOnly: openOnly, limit: limit)
    }

    func review(id: String) async -> ReviewRecord? { await base.review(id: id) }

    func saveReview(_ draft: ReviewDraft) async throws -> ReviewRecord {
        lock.withLock { saving = true }
        if let saveGate {
            for await _ in saveGate { break }
        }
        try await Task.sleep(for: saveDelay)
        if failSave { throw CocoaError(.fileWriteOutOfSpace) }
        return try await base.saveReview(draft)
    }

    func updateReview(id: String, draft: ReviewDraft) async throws -> ReviewRecord {
        try await base.updateReview(id: id, draft: draft)
    }

    func setNoteStatus(
        version: ReviewVersion, note: Int, status: ReviewNoteStatus, reopenComment: String?
    ) async throws -> ReviewRecord {
        try await base.setNoteStatus(version: version, note: note, status: status, reopenComment: reopenComment)
    }

    func deleteReview(_ version: ReviewVersion) async throws { try await base.deleteReview(version) }

    func copyPrompt(for version: ReviewVersion) async -> String? { await base.copyPrompt(for: version) }

    func imageURL(reviewID: String, filename: String) -> URL {
        base.imageURL(reviewID: reviewID, filename: filename)
    }

    func imageData(version: ReviewVersion, filename: String) -> Data? {
        base.imageData(version: version, filename: filename)
    }

    func snapshotElements(deviceID: DeviceID, tree: UIElement) async -> [ReviewElementAnchor] {
        lock.withLock { freezing = true }
        if let freezeGate {
            for await _ in freezeGate { break }
        }
        return await base.snapshotElements(deviceID: deviceID, tree: tree)
    }

    func discardScreen(deviceID: DeviceID) {
        lock.withLock { discardedIDs.append(deviceID) }
    }

    func updates() -> AsyncStream<Void> { base.updates() }
}
