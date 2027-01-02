import Foundation
import SwiftUI

@main
struct StayApp: App {
    var body: some Scene {
        WindowGroup { StayView() }
    }
}

struct StayView: View {
    @State private var nights = 3
    @State private var breakfast = false
    @State private var guest = ""
    @State private var reserved = false

    private var total: Int { nights * (breakfast ? 146 : 128) }

    var body: some View {
        NavigationStack {
            List {
                Section("Your stay") {
                    Stepper("Nights: \(nights)", value: $nights, in: 1...14)
                    Toggle("Breakfast", isOn: $breakfast)
                    TextField("Guest name", text: $guest)
                }
                Section {
                    LabeledContent("Total", value: "$\(total)")
                    Button("Reserve") { reserved = true }
                        .disabled(guest.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
            .navigationTitle("Lakeside Cabin")
        }
        .sheet(isPresented: $reserved) {
            ReservedView(guest: guest) { reserved = false }
        }
    }
}

struct ReservedView: View {
    let guest: String
    let done: () -> Void

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: "checkmark.circle.fill").font(.largeTitle)
            Text("See you soon, \(guest)").font(.title2)
            Button("Done", action: done)
        }
        .padding()
    }
}

#Preview("Reserved") {
    ReservedView(guest: "Robin") {}
}
