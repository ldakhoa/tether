import Darwin

/// The Mac processes of a running simulator, for measuring what the guest does.
public enum SimulatorGuestProcesses {
    /// The processes of the simulator `udid`, whatever device set it is in. Empty when it does
    /// not run.
    public static func list(udid: String) -> [pid_t] {
        SimulatorProcesses.members(ofDevice: udid, in: SimulatorProcesses.read())
    }
}
