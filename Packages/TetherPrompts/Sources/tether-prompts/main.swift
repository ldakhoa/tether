import CoreGraphics
import Foundation
import TetherCore
import TetherPrompts

let usage = """
    usage: tether-prompts <command> [arguments] [tree.json | -]

      recognize [--json] [file]          the prompt or alert in the tree, or "no prompt"
      answer <choice> [--json] [file]    the button an answer would tap, as "tap <x> <y>" and
                                         its label; <choice> is accept, dismiss, a role
                                         (allowOnce, dontAllow…) or a button label
      element <identifier> [file]        "<x> <y>" and the label of the element with this
                                         accessibility identifier

    The tree is JSON as `tether-sim ui <device> --json` prints it, read from the file or from
    standard input. Exit status: 0 done, 1 usage or unreadable tree, 2 no prompt (or no such
    element), 3 the prompt needs the person, 4 no button fits the choice.
    """

func fail(_ message: String, status: Int32 = 1) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(status)
}

func readTree(_ path: String?) -> UIElement {
    let data: Data
    if let path, path != "-" {
        guard let contents = FileManager.default.contents(atPath: path) else { fail("Cannot read \(path).") }
        data = contents
    } else {
        data = FileHandle.standardInput.readDataToEndOfFile()
    }
    do {
        return try JSONDecoder().decode(UIElement.self, from: data)
    } catch {
        fail("Not a UI tree: \(error)")
    }
}

func point(_ value: CGPoint) -> String { String(format: "%.1f %.1f", value.x, value.y) }

func printJSON<T: Encodable>(_ value: T) {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
    print(String(decoding: (try? encoder.encode(value)) ?? Data(), as: UTF8.self))
}

func describe(_ prompt: Prompt) {
    var kind = prompt.kind.rawValue
    if let permission = prompt.permission { kind += " \(permission.rawValue)" }
    print("prompt \(kind)")
    if let app = prompt.app { print("app \(app)") }
    if let title = prompt.title { print("title \(title)") }
    if let message = prompt.message { print("message \(message.replacingOccurrences(of: "\n", with: " / "))") }
    for button in prompt.buttons {
        print("button \(button.role.rawValue) \"\(button.label)\" at \(point(button.center))\(button.isEnabled ? "" : " disabled")")
    }
    print("layout \(prompt.layout.rawValue)")
    print(prompt.needsPerson ? "needs the person" : "an agent may answer")
    if !prompt.matchedText { print("text not recognised: kind and roles from structure only") }
}

var arguments = Array(CommandLine.arguments.dropFirst())
let json = arguments.contains("--json")
arguments.removeAll { $0 == "--json" }
guard let command = arguments.first else { fail(usage) }

switch command {
case "recognize", "recognise":
    let tree = readTree(arguments.count > 1 ? arguments[1] : nil)
    guard let prompt = PromptRecognizer().recognize(tree) else {
        if json { print("null") } else { print("no prompt") }
        exit(2)
    }
    if json { printJSON(prompt) } else { describe(prompt) }

case "answer":
    guard arguments.count > 1 else { fail(usage) }
    let choice = PromptChoice(arguments[1])
    let tree = readTree(arguments.count > 2 ? arguments[2] : nil)
    guard let prompt = PromptRecognizer().recognize(tree) else { fail("no prompt", status: 2) }
    do {
        let button = try prompt.button(for: choice)
        if json {
            printJSON(button)
        } else {
            print("tap \(point(button.center))")
            print("button \(button.role.rawValue) \"\(button.label)\" of \(prompt.summary)")
        }
    } catch let error as PromptError {
        let status: Int32
        switch error {
        case .needsPerson: status = 3
        case .noMatchingButton, .ambiguous: status = 4
        default: status = 1
        }
        fail(error.localizedDescription, status: status)
    }

case "element":
    guard arguments.count > 1 else { fail(usage) }
    let tree = readTree(arguments.count > 2 ? arguments[2] : nil)
    guard let element = tree.first(where: { $0.identifier == arguments[1] }) else { fail("no element \(arguments[1])", status: 2) }
    print("\(point(element.center)) \(element.label ?? element.value ?? "")")

default:
    fail(usage)
}
