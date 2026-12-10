import Foundation
import Testing
@testable import TetherAndroid

struct AndroidDebugActionsTests {
    @Test func photosGoToPicturesAndVideosToMovies() {
        #expect(AndroidDebugActions.mediaPath(for: URL(filePath: "/Users/someone/Beach.HEIC")) == "/sdcard/Pictures/Beach.HEIC")
        #expect(AndroidDebugActions.mediaPath(for: URL(filePath: "/Users/someone/clip.mov")) == "/sdcard/Movies/clip.mov")
        #expect(AndroidDebugActions.mediaPath(for: URL(filePath: "/Users/someone/clip.mp4")) == "/sdcard/Movies/clip.mp4")
        #expect(AndroidDebugActions.mediaPath(for: URL(filePath: "/Users/someone/notes.txt")) == nil)
        #expect(AndroidDebugActions.mediaPath(for: URL(filePath: "/Users/someone/no-extension")) == nil)
    }

    @Test func fileNamesBecomeOnePlainShellWord() {
        #expect(AndroidDebugActions.safeName("My Photo (1).jpg") == "My_Photo__1_.jpg")
        #expect(AndroidDebugActions.safeName("it's;rm -rf.png") == "it_s_rm_-rf.png")
        #expect(AndroidDebugActions.safeName(".hidden.png") == "_.hidden.png")
        #expect(AndroidDebugActions.safeName("Ảnh.png") == "_nh.png")
    }

    @Test func commandsQuoteWhatTheyAreGiven() {
        #expect(AndroidDebugActions.write(size: 42, to: "/sdcard/Pictures/a.png")
            == "sh -c 'head -c 42 > \"$0\"' '/sdcard/Pictures/a.png'")
        #expect(AndroidDebugActions.scan("/sdcard/Movies/b.mp4")
            == "am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d 'file:///sdcard/Movies/b.mp4'")
        #expect(AndroidDebugActions.trimMemory(package: "com.example.notes")
            == "am send-trim-memory 'com.example.notes' RUNNING_CRITICAL")
        #expect(AndroidDebugActions.pasteKeyCode == 279)
    }
}
