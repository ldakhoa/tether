import Testing
@testable import TetherCore

struct NetworkProxyCredentialsTests {
    @Test func aRandomPasswordIsEasyToTypeAndNewEachTime() {
        let made = (0..<200).map { _ in NetworkProxyCredentials.random() }
        #expect(Set(made.map(\.password)).count == made.count)
        for credentials in made {
            #expect(credentials.user == "tether")
            #expect(credentials.password.count == 12)
            #expect(credentials.password.allSatisfy { $0.isASCII && $0.isLowercase && !"ilo".contains($0) })
        }
    }

    @Test func thePasswordIsNotPrinted() {
        let status = NetworkCaptureStatus(
            deviceID: "D", isCapturing: true, proxyCredentials: NetworkProxyCredentials(user: "tether", password: "madeuppassword"))
        var dumped = ""
        dump(status, to: &dumped)
        #expect(!dumped.contains("madeuppassword"))
        #expect(!"\(status)".contains("madeuppassword"))
    }
}
