import CoreGraphics
import Foundation
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting

@Suite("Review bridge")
struct ReviewBridgeTests {
    @Test(arguments: [Optional("original"), "replacement", nil])
    func resolvingAnEmulatorNoteChecksTheInstallationBeforeOpening(current: String?) async throws {
        let scratch = FileManager.default.temporaryDirectory.appending(path: "TetherReviewBridge-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: scratch) }
        let service = LiveReviewService(folder: scratch)
        var phone = FakeBackend.sampleDevices()[0]
        phone.kind = .emulator
        phone.platform = .android
        phone.emulatorGeneration = current
        let backend = FakeBackend(devices: [phone])
        let fixture = Fixture(options: { $0.reviewsFolder = scratch }, registryBackends: { _ in [backend] })
        service.attach(server: fixture.server)
        let client = try await fixture.started()
        defer { client.close() }
        do {
            let draft = ReviewDraft(
                deviceId: phone.id.rawValue, deviceName: phone.name, deviceKind: "emulator", deviceGeneration: "original",
                screens: [ReviewScreenDraft(size: ReviewSize(width: 402, height: 874), scale: 1, pngData: Data())],
                notes: [ReviewNoteDraft(
                    number: 1, text: "Check the button",
                    shapes: [.rect(frame: ReviewRect(x: 20, y: 40, width: 160, height: 32), color: "#ff3b30")]
                )]
            )
            let saved = try await service.saveReview(draft)
            #expect(backend.fakeSession(for: phone.id) == nil)
            let result = try await client.call("resolve_note", [
                "review_id": .string(saved.id), "note": 1, "summary": "Updated the button",
            ])
            let updated = try #require(await service.review(id: saved.id))
            if current == "original" {
                #expect(!result.isError)
                #expect(result.text.contains("After-crop saved"))
                #expect(updated.notes.first?.status == .resolved)
                #expect(backend.fakeSession(for: phone.id) != nil)
            } else {
                #expect(result.isError)
                #expect(result.text.contains("capture_after: false"))
                #expect(updated == saved)
                #expect(backend.fakeSession(for: phone.id) == nil)
            }
        } catch {
            await fixture.server.stop()
            throw error
        }
        await fixture.server.stop()
    }

    enum DelayedSave: CaseIterable, Sendable {
        case discardAfterSave, discardBeforeSave, retireBeforeSave, excludeElements
    }

    @Test(arguments: DelayedSave.allCases)
    func delayedReviewSaveSetsTheNextAgentBaseline(_ ordering: DelayedSave) async throws {
        let scratch = FileManager.default.temporaryDirectory.appending(path: "TetherReviewBridge-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: scratch) }
        let fixture = Fixture(options: { $0.reviewsFolder = scratch })
        let service = LiveReviewService(folder: scratch, server: fixture.server)
        let client = try await fixture.started()
        defer { client.close() }

        let phone = try await fixture.phone()
        let id = phone.device.id
        let buttonFrame = CGRect(x: 20, y: 80, width: 160, height: 40)
        func screen(_ label: String, value: String? = nil) -> UIElement {
            UIElement(role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: [
                UIElement(role: "Button", label: label, value: value, identifier: label, frame: buttonFrame)
            ])
        }

        phone.setUITree(screen("Browse"))
        let previous = try await client.call("describe_ui", ["device": .string(id.rawValue), "refs": true])
        try #require(!previous.isError && previous.text.contains("Browse"))
        let frozen = screen("Reserve", value: "Pending")
        phone.setUITree(frozen)
        let anchors = await service.snapshotElements(deviceID: id, tree: frozen)
        let reference = try #require(anchors.first { $0.label == "Reserve" }?.reference)
        let includesElements = ordering != .excludeElements
        let draft = ReviewDraft(
            deviceId: id.rawValue, deviceName: phone.device.name, deviceKind: "simulator",
            outcome: .submitted, context: ReviewContextOptions(includeElements: includesElements),
            screens: [ReviewScreenDraft(
                size: ReviewSize(width: 402, height: 874), scale: 1,
                pngData: Data(), elements: includesElements ? anchors : []
            )],
            notes: [ReviewNoteDraft(number: 1, text: "Check the reservation button")]
        )

        let gate = AsyncStream<Void>.makeStream()
        async let saved: ReviewRecord = {
            for await _ in gate.stream {}
            try Task.checkCancellation()
            return try await service.saveReview(draft)
        }()
        defer { gate.continuation.finish() }

        let target: JSON = ["device": .string(id.rawValue), "ref": .string(reference)]
        let events = phone.events
        let pendingTap = try await client.call("tap", target)
        #expect(pendingTap.isError && pendingTap.text.hasPrefix("stale_ref: \(reference) "), "\(pendingTap.text)")
        #expect(phone.events == events)
        switch ordering {
        case .discardBeforeSave:
            service.discardScreen(deviceID: id)
        case .retireBeforeSave:
            fixture.server.virtualDeviceRetired(id)
        case .discardAfterSave, .excludeElements:
            break
        }

        gate.continuation.finish()
        _ = try await saved
        if ordering == .discardAfterSave {
            // ReviewCenter defers the ordinary close's discard until the save returns.
            service.discardScreen(deviceID: id)
        }

        let tap = try await client.call("tap", target)
        if ordering == .discardAfterSave {
            #expect(!tap.isError, "\(tap.text)")
            let center = CGPoint(x: buttonFrame.midX, y: buttonFrame.midY)
            #expect(phone.events.dropFirst(events.count).contains(.touch(.began, center)))
        } else {
            #expect(tap.isError && tap.text.hasPrefix("stale_ref: \(reference) "), "\(tap.text)")
            #expect(phone.events == events)
        }

        phone.setUITree(screen("Reserve", value: "Ready"))
        let next = try await client.call("settle", ["device": .string(id.rawValue), "format": "json"])
        try #require(!next.isError, "\(next.text)")
        let result = try JSONDecoder().decode(JSON.self, from: Data(next.text.utf8))
        let diff = try #require(result["diff"])
        if ordering == .discardAfterSave {
            let changed = try #require(diff["changed"]?[0])
            #expect(changed["ref"] == .string(reference))
            #expect(changed["before"]?["value"] == "Pending")
            #expect(changed["after"]?["value"] == "Ready")
        } else {
            let added = try #require(diff["added"]?.array.first { $0["label"] == "Reserve" })
            #expect(added["ref"] != nil && added["ref"] != .string(reference))
            #expect(diff["changed"] == .array([]))
            let removed = diff["removed"]?.array.compactMap { $0["label"]?.string }
            #expect(removed == (ordering == .retireBeforeSave ? [] : ["Browse"]))
        }
        await fixture.server.stop()
    }

    final class ScriptedReviewHost: ReviewHostProvider {
        let handler: @Sendable (ReviewRequest) async -> ReviewHostOutcome

        init(_ handler: @escaping @Sendable (ReviewRequest) async -> ReviewHostOutcome) {
            self.handler = handler
        }

        func requestReview(_ request: ReviewRequest) async -> ReviewHostOutcome {
            await handler(request)
        }
    }

    @Test func oldReviewActionsCannotAffectAReplacement() async throws {
        let scratch = FileManager.default.temporaryDirectory.appending(path: "TetherReviewBridge-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: scratch) }
        let service = LiveReviewService(folder: scratch)
        func draft(_ device: String) -> ReviewDraft {
            ReviewDraft(
                deviceId: device, deviceName: device, deviceKind: "simulator",
                screens: [ReviewScreenDraft(size: ReviewSize(width: 30, height: 50), scale: 1, pngData: Data(device.utf8))],
                notes: [ReviewNoteDraft(number: 1, text: "Check \(device)")]
            )
        }
        let old = try await service.saveReview(draft("Phone"))
        let list = await service.listReviews(deviceID: nil, openOnly: false, limit: 10)
        let row = try #require(list.first)
        #expect(row.version == old.version)
        #expect(!old.version.editToken.isEmpty)
        #expect(service.imageData(version: old.version, filename: "screen-1.png") == Data("Phone".utf8))
        #expect(await service.copyPrompt(for: row.version)?.contains("Check Phone") == true)
        try await service.deleteReview(old.version)
        let replacement = try await service.saveReview(draft("Tablet"))
        #expect(replacement.id == old.id)
        #expect(service.imageData(version: old.version, filename: "screen-1.png") == nil)
        #expect(await service.copyPrompt(for: row.version) == nil)
        await #expect(throws: ReviewServiceError.self) {
            _ = try await service.setNoteStatus(version: old.version, note: 1, status: .accepted, reopenComment: nil)
        }
        await #expect(throws: ReviewServiceError.self) {
            try await service.deleteReview(row.version)
        }
        #expect(await service.review(id: replacement.id) == replacement)
        let accepted = try await service.setNoteStatus(
            version: replacement.version, note: 1, status: .accepted, reopenComment: nil
        )
        #expect(accepted.version != replacement.version)
        await #expect(throws: ReviewServiceError.self) {
            try await service.deleteReview(replacement.version)
        }
        #expect(await service.review(id: accepted.id) == accepted)
        try await service.deleteReview(accepted.version)
        #expect(await service.review(id: accepted.id) == nil)
    }

    @Test func liveReviewServiceSharesStoreAndLiveRefsWithAgentServer() async throws {
        let scratch = FileManager.default.temporaryDirectory
            .appending(path: "TetherReviewBridge-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: scratch) }

        let service = LiveReviewService(folder: scratch)
        let host = ScriptedReviewHost { request in
            let tree = UIElement(
                role: "Application",
                frame: CGRect(x: 0, y: 0, width: 402, height: 874),
                children: [
                    UIElement(
                        role: "Button",
                        label: "Reserve",
                        identifier: "reserve",
                        frame: CGRect(x: 20, y: 740, width: 362, height: 52)
                    )
                ]
            )
            let anchors = await service.snapshotElements(deviceID: request.deviceID, tree: tree)
            let draft = ReviewDraft(
                deviceId: request.deviceID.rawValue,
                deviceName: request.deviceName,
                deviceKind: "simulator",
                requestedBy: request.client?.name,
                prompt: request.message,
                outcome: .submitted,
                screens: [
                    ReviewScreenDraft(
                        title: "Booking",
                        bundleId: "com.example.Lakeside",
                        size: ReviewSize(width: 402, height: 874),
                        scale: 1,
                        pngData: Data(),
                        elements: anchors
                    )
                ],
                notes: [
                    ReviewNoteDraft(
                        number: 1,
                        screenIndex: 1,
                        kind: .change,
                        text: "Put price on button",
                        shapes: [.rect(frame: ReviewRect(x: 20, y: 740, width: 362, height: 52), color: "#ff3b30")],
                        elements: anchors
                    )
                ]
            )
            guard let saved = try? await service.saveReview(draft) else { return .declined }
            return .submitted(reviewID: saved.id)
        }

        let fixture = Fixture(options: {
            $0.reviewsFolder = scratch
            $0.reviews = host
        })
        service.attach(server: fixture.server)

        let client = try await fixture.started()
        defer {
            client.close()
        }

        let result = try await client.call("request_review", ["message": "Please check Reserve button"])
        #expect(result.text.contains("Review r1"))
        #expect(result.text.contains("@e1 Button \"Reserve\""))
        #expect(result.text.contains("Put price on button"))

        let listed = await service.listReviews(deviceID: nil, openOnly: true, limit: 10)
        #expect(listed.count == 1)
        #expect(listed[0].id == "r1")
        #expect(listed[0].previewText == "Put price on button")

        // In-place update preserves id ("r1"), updates note text, and keeps list length at 1.
        let beforeEdit = try #require(await service.review(id: "r1"))
        let editedDraft = ReviewDraft(
            deviceId: beforeEdit.deviceId,
            deviceName: beforeEdit.deviceName,
            deviceKind: beforeEdit.deviceKind,
            expectedRevision: beforeEdit.revision,
            outcome: .submitted,
            screens: beforeEdit.screens.map {
                ReviewScreenDraft(
                    title: $0.title,
                    bundleId: $0.bundleId,
                    size: $0.size,
                    scale: $0.scale,
                    pngData: Data(),
                    elements: $0.elements
                )
            },
            notes: [
                ReviewNoteDraft(
                    number: 1,
                    screenIndex: 1,
                    kind: .change,
                    text: "Put total price on Reserve button",
                    shapes: beforeEdit.notes[0].shapes,
                    elements: beforeEdit.notes[0].elements
                ),
                ReviewNoteDraft(
                    number: 2,
                    screenIndex: 1,
                    kind: .bug,
                    text: "Contrast too low",
                    shapes: [.text(at: ReviewPoint(x: 40, y: 80), text: "Contrast too low", color: "#ff3b30")]
                ),
            ]
        )
        let edited = try await service.updateReview(id: "r1", draft: editedDraft)
        #expect(edited.id == "r1")
        #expect(beforeEdit.revision != nil)
        #expect(edited.revision != beforeEdit.revision)
        await #expect(throws: ReviewServiceError.self) {
            _ = try await service.updateReview(id: "r1", draft: editedDraft)
        }
        #expect(await service.review(id: "r1") == edited)
        #expect(edited.notes.count == 2)
        #expect(edited.notes[0].text == "Put total price on Reserve button")
        let listedAfterEdit = await service.listReviews(deviceID: nil, openOnly: true, limit: 10)
        #expect(listedAfterEdit.count == 1)
        #expect(listedAfterEdit[0].previewText == "Put total price on Reserve button")

        // Restore single note before resolve_note check.
        let singleNoteDraft = ReviewDraft(
            deviceId: beforeEdit.deviceId,
            deviceName: beforeEdit.deviceName,
            deviceKind: beforeEdit.deviceKind,
            expectedRevision: edited.revision,
            outcome: .submitted,
            screens: editedDraft.screens,
            notes: [editedDraft.notes[0]]
        )
        _ = try await service.updateReview(id: "r1", draft: singleNoteDraft)

        let resolved = try await client.call("resolve_note", [
            "review_id": "r1",
            "note": 1,
            "summary": "Added price to Reserve button",
            "capture_after": false,
        ])
        #expect(resolved.text.contains("All notes in this review are now addressed."))

        let updated = try #require(await service.review(id: "r1"))
        #expect(updated.notes[0].status == .resolved)
        #expect(updated.notes[0].resolution?.summary == "Added price to Reserve button")

        let accepted = try await service.setNoteStatus(version: updated.version, note: 1, status: .accepted, reopenComment: nil)
        #expect(accepted.notes[0].status == .accepted)

        await fixture.server.stop()
    }
}
