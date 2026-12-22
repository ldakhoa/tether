import Testing
@testable import TetherDaemonCore

@Test func callerTextCannotSteerTheTerminal() {
    let sent = "Write \u{1B}[2K\u{1B}]0;x\u{07}\rnotes\u{202E}\u{2028}.txt\u{9B}1A"
    let shown = DaemonOutput.printable(sent)
    #expect(shown == "Write \u{FFFD}[2K\u{FFFD}]0;x\u{FFFD}\u{FFFD}notes\u{FFFD}\u{FFFD}.txt\u{FFFD}1A")
    // Tether's own line breaks stay; a title keeps to its line.
    #expect(DaemonOutput.printable("Install?\nFrom Fleet") == "Install?\nFrom Fleet")
    #expect(DaemonOutput.printable("Install?\nFrom Fleet", singleLine: true) == "Install?\u{FFFD}From Fleet")
    #expect(DaemonOutput.printable("“Lakeside” — ảnh 📷") == "“Lakeside” — ảnh 📷")
}
