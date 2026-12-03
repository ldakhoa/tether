import SwiftUI
import TetherRemoteClient
import UIKit

/// The mirrored screen. Fingers on it become touches on the device, one finger each, and when it
/// has keyboard focus the keys typed go to the device.
struct MirrorSurfaceView: UIViewRepresentable {
    let model: MirrorModel

    func makeUIView(context: Context) -> MirrorSurface {
        MirrorSurface(model: model)
    }

    func updateUIView(_ view: MirrorSurface, context: Context) {
        view.update(info: model.info, orientation: model.orientation)
        if model.keyboardShown, !view.isFirstResponder {
            view.becomeFirstResponder()
        } else if !model.keyboardShown, view.isFirstResponder {
            view.resignFirstResponder()
        }
    }
}

final class MirrorSurface: UIView, UIKeyInput {
    private let model: MirrorModel
    private var info: StreamInfo?
    private var orientation: RemoteOrientation = .portrait
    /// The finger number given to each touch while it is down.
    private var fingers: [ObjectIdentifier: Int] = [:]

    init(model: MirrorModel) {
        self.model = model
        super.init(frame: .zero)
        isMultipleTouchEnabled = true
        isAccessibilityElement = true
        accessibilityIdentifier = "mirror"
        accessibilityLabel = "Device screen"
        accessibilityTraits = .allowsDirectInteraction
        layer.addSublayer(model.renderer.layer)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    func update(info: StreamInfo?, orientation: RemoteOrientation) {
        guard info != self.info || orientation != self.orientation else { return }
        self.info = info
        self.orientation = orientation
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let video = model.renderer.layer
        guard let info else {
            video.frame = .zero
            return
        }
        // The frames are always the portrait framebuffer; turn the layer to show them upright.
        let frame = MirrorGeometry.pictureFrame(in: bounds.size, info: info, orientation: orientation)
        let turns = MirrorGeometry.quarterTurns(orientation)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        video.transform = CATransform3DIdentity
        video.bounds = CGRect(origin: .zero, size: turns % 2 == 0 ? frame.size : CGSize(width: frame.height, height: frame.width))
        video.position = CGPoint(x: frame.midX, y: frame.midY)
        video.transform = CATransform3DMakeRotation(CGFloat(turns) * .pi / 2, 0, 0, 1)
        CATransaction.commit()
    }

    // MARK: Touch

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        send(touches, phase: .began)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        send(touches, phase: .moved)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        send(touches, phase: .ended)
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        send(touches, phase: .cancelled)
    }

    private func send(_ touches: Set<UITouch>, phase: RemoteTouchPhase) {
        guard let info else { return }
        var remote: [RemoteTouch] = []
        for touch in touches {
            let key = ObjectIdentifier(touch)
            let finger: Int
            if phase == .began {
                // A touch that starts beside the picture does nothing.
                guard MirrorGeometry.normalizedPoint(touch.location(in: self), in: bounds.size, info: info, orientation: orientation) != nil else {
                    continue
                }
                finger = (0...).first { candidate in !fingers.values.contains(candidate) } ?? 0
                fingers[key] = finger
            } else {
                guard let known = fingers[key] else { continue }
                finger = known
                if phase == .ended || phase == .cancelled { fingers[key] = nil }
            }
            guard let point = MirrorGeometry.normalizedPoint(
                touch.location(in: self), in: bounds.size, info: info, orientation: orientation, clamped: true
            ) else { continue }
            remote.append(MirrorGeometry.touch(finger: finger, phase: phase, at: point))
        }
        model.send(remote.sorted { $0.finger < $1.finger })
    }

    // MARK: Keyboard

    override var canBecomeFirstResponder: Bool { true }
    var hasText: Bool { true }
    var keyboardType: UIKeyboardType = .default
    var autocorrectionType: UITextAutocorrectionType = .no
    var autocapitalizationType: UITextAutocapitalizationType = .none
    var spellCheckingType: UITextSpellCheckingType = .no
    var smartQuotesType: UITextSmartQuotesType = .no
    var smartDashesType: UITextSmartDashesType = .no
    var smartInsertDeleteType: UITextSmartInsertDeleteType = .no

    func insertText(_ text: String) {
        if text == "\n" {
            model.press(key: 0x28)  // Return
        } else {
            model.type(text)
        }
    }

    func deleteBackward() {
        model.press(key: 0x2A)  // Delete (backspace)
    }

    /// A hardware keyboard sends keys as they are, shortcuts included.
    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        var handled = false
        for press in presses {
            guard let key = press.key, isFirstResponder else { continue }
            let usage = UInt16(key.keyCode.rawValue)
            // Modifier keys on their own travel with the next key.
            if (0xE0...0xE7).contains(usage) { handled = true; continue }
            model.press(key: usage, modifiers: Self.modifiers(key.modifierFlags))
            handled = true
        }
        if !handled { super.pressesBegan(presses, with: event) }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !presses.contains(where: { $0.key != nil }) || !isFirstResponder { super.pressesEnded(presses, with: event) }
    }

    static func modifiers(_ flags: UIKeyModifierFlags) -> UInt8 {
        var bits: UInt8 = 0
        if flags.contains(.shift) || flags.contains(.alphaShift) { bits |= 1 << 0 }
        if flags.contains(.control) { bits |= 1 << 1 }
        if flags.contains(.alternate) { bits |= 1 << 2 }
        if flags.contains(.command) { bits |= 1 << 3 }
        return bits
    }
}
