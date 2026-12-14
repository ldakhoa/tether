import CoreGraphics
import Foundation
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting

@Suite("Review bridge")
struct ReviewBridgeTests {
    final class ScriptedReviewHost: ReviewHostProvider {
        let handler: @Sendable (ReviewRequest) async -> ReviewHostOutcome

        init(_ handler: @escaping @Sendable (ReviewRequest) async -> ReviewHostOutcome) {
            self.handler = handler
        }

        func requestReview(_ request: ReviewRequest) async -> ReviewHostOutcome {
            await handler(request)
        }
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

        let accepted = try await service.setNoteStatus(reviewID: "r1", note: 1, status: .accepted, reopenComment: nil)
        #expect(accepted.notes[0].status == .accepted)

        await fixture.server.stop()
    }
}
