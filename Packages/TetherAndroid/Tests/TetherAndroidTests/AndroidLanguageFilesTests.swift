import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

struct AndroidLanguageFilesTests {
    /// The first lines `am get-config` printed on the API 29 emulator.
    private let config = """
        config: mcc310-mnc260-en-rUS-ldltr-sw360dp-w360dp-h568dp-normal-notlong-notround-nowidecg-lowdr-port-notnight-xhdpi-finger-keysexposed-qwerty-navexposed-dpad-1184x720-v29
        abi: arm64-v8a
        """

    @Test func theLanguageAndRegionAreReadFromTheConfiguration() {
        #expect(AndroidLocales.locale(fromConfig: config) == DeviceLocale(language: "en", region: "US"))
        #expect(AndroidLocales.locale(fromConfig: "config: mcc310-mnc260-fr-ldltr-sw360dp-port-v29") == DeviceLocale(language: "fr"))
        #expect(
            AndroidLocales.locale(fromConfig: "config: mcc0-mnc0-b+sr+Latn+RS-ldltr-sw411dp-v34")
                == DeviceLocale(language: "sr-Latn", region: "RS"))
        #expect(
            AndroidLocales.locale(fromConfig: "config: mcc0-mnc0-pt-rBR-ldltr-tv-v34") == DeviceLocale(language: "pt", region: "BR"))
        // A qualifier that is only two or three letters is not a language.
        #expect(AndroidLocales.locale(fromConfig: "config: mcc0-mnc0-ldltr-tv-sw411dp-v34") == nil)
        #expect(AndroidLocales.locale(fromConfig: "") == nil)
        #expect(AndroidLocales.locale(fromConfig: "Error: no service") == nil)
    }

    @Test func thePropertiesAreTheFallback() {
        #expect(AndroidLocales.locale(fromProperties: "\nen-US\n") == DeviceLocale(language: "en", region: "US"))
        #expect(AndroidLocales.locale(fromProperties: "fr-FR\nen-US\n") == DeviceLocale(language: "fr", region: "FR"))
        #expect(AndroidLocales.locale(fromProperties: "\n\n") == nil)
    }

    @Test func aDeviceThatCannotChangeItsLanguageSaysSoInOneSentence() {
        // The text the session throws: no root, no way. It must name the device and say what to do by hand.
        let error = DeviceError.operationFailed(
            "Android does not let adb change the system language without root, so the language of Pixel cannot be changed from here; Settings › System › Languages changes it by hand.")
        #expect(error.localizedDescription.hasPrefix("Android does not let adb change the system language without root"))
        #expect(error.localizedDescription.filter { $0 == "." }.count == 1)
    }

    // MARK: Files

    @Test func listingsAreReadLineByLine() {
        let output = """
            directory|4096|1796385250|./Docs
            symbolic link|15|1796385083|./link
            regular file|3000000|1796385250|./huge.bin
            regular empty file|0|1796385250|./empty.bin
            fifo|0|1796385250|./pipe
            regular file|12|1796385250|./a|b c.txt
            nonsense
            """
        let entries = AndroidAppFiles.entries(fromListing: output)
        #expect(entries.map(\.name) == ["Docs", "link", "huge.bin", "empty.bin", "pipe", "a|b c.txt"])
        #expect(entries.map(\.kind) == [.folder, .link, .file, .file, .other, .file])
        #expect(entries[2].size == 3_000_000)
        #expect(entries[0].size == 0)
        #expect(entries[2].modified == 1_796_385_250)
        #expect(AndroidAppFiles.entries(fromListing: "").isEmpty)
    }

    @Test func aSingleFilesAnswerTakesItsNameFromTheCaller() {
        let entry = AndroidAppFiles.entry(fromStat: "regular file|6|1796385082", name: "a.txt")
        #expect(entry == AppFileEntry(name: "a.txt", kind: .file, size: 6, modified: 1_796_385_082))
        #expect(AndroidAppFiles.entry(fromStat: "garbage", name: "a.txt") == nil)
    }

    @Test func aPathIsSplitIntoFoldersAndAName() {
        #expect(AndroidAppFiles.split("files/Docs/a.txt").folders == ["files", "Docs"])
        #expect(AndroidAppFiles.split("files/Docs/a.txt").name == "a.txt")
        #expect(AndroidAppFiles.split("a.txt").folders.isEmpty)
    }

    @Test func everyArgumentIsQuotedSoAWeirdNameStaysOneArgument() {
        let command = AndroidAppFiles.command(package: "dev.x.y", script: "echo \"$1\"", components: ["files", "it's here", "$(rm -rf x)"])
        #expect(command.hasPrefix("run-as 'dev.x.y' sh -c 'echo \"$1\"' sh "))
        #expect(command.hasSuffix("'files' 'it'\\''s here' '$(rm -rf x)'"))
    }

    @Test func aPushReadsExactlyTheBytesItWasGiven() {
        let command = AndroidAppFiles.pushCommand(package: "dev.x.y", size: 300_000, staging: "./files/.big.bin.tether-part", target: "./files/big.bin")
        #expect(command.contains("head -c 300000 > \"$1\" && mv -f \"$1\" \"$2\""))
        #expect(command.hasSuffix("'./files/.big.bin.tether-part' './files/big.bin'"))
    }

    @Test func theScriptsRefuseLinksAndFoldersOutsideTheApp() {
        for script in [AndroidAppFiles.listScript, AndroidAppFiles.infoScript, AndroidAppFiles.pullScript(limit: nil), AndroidAppFiles.pushPrepareScript] {
            #expect(script.contains("[ -L \"$cur\" ]") || script.contains("[ -L \"$target\" ]"), "\(script)")
            #expect(script.contains("case \"$dir\" in \"$root\"|\"$root\"/*) ;; *) exit 3;; esac"), "\(script)")
        }
        #expect(AndroidAppFiles.pullScript(limit: 1000).contains("head -c 1000 \"$target\""))
        #expect(AndroidAppFiles.pullScript(limit: nil).contains("cat \"$target\""))
        // Only the push script creates anything, and only folders.
        #expect(AndroidAppFiles.pushPrepareScript.contains("mkdir \"$cur\""))
        #expect(!AndroidAppFiles.listScript.contains("mkdir"))
        #expect(!AndroidAppFiles.infoScript.contains("mkdir"))
    }

    @Test func whatWentWrongIsOneSentence() {
        func message(_ status: Int32, _ text: String = "", path: String = "files/a.txt") -> String {
            AndroidAppFiles.problem(exitStatus: status, message: text, package: "dev.x.y", device: "Pixel", path: path).localizedDescription
        }
        #expect(message(1, "run-as: package not debuggable: dev.x.y").contains("dev.x.y is not debuggable"))
        #expect(message(1, "run-as: package not debuggable: dev.x.y").contains("built as debuggable"))
        #expect(message(1, "run-as: unknown package: dev.x.y").contains("is not installed on Pixel"))
        #expect(message(1, "run-as: something new").contains("something new"))
        #expect(message(3).contains("leads out of the app's storage through a link"))
        #expect(message(4).contains("is not a folder"))
        #expect(message(5).contains("nothing at \"files/a.txt\""))
        #expect(message(6).contains("not a regular file"))
        #expect(message(9).contains("is a folder"))
        #expect(message(5, path: "").contains("the app's data directory"))
        #expect(message(77).contains("Could not reach"))
    }
}
