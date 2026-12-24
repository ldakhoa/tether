import TetherSimulator

/// What a Mac that gives each device to one person says when Simulator shares this Mac's clipboard
/// with every simulator: whoever controls a simulator here can paste in it what was last copied
/// on this Mac. Tether reads Simulator's preference and never changes it.
enum DaemonPasteboardNotice {
    static func notice(options: DaemonOptions, syncs: () -> Bool = { SimulatorPasteboardSync.isOn() }) -> String? {
        guard options.deviceSessions, !options.demo, !options.androidOnly, syncs() else { return nil }
        let window = options.simulatorWindow ? " Until then --simulator-window opens no window." : ""
        return "Simulator syncs its pasteboard with this Mac's clipboard, so whoever controls a simulator "
            + "here can paste what was last copied on this Mac. \(SimulatorPasteboardSync.turnOff); "
            + "Tether does not change it." + window
    }
}
