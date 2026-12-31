import SwiftUI

@main
struct RoundsApp: App {
    var body: some Scene { WindowGroup { Scoreboard() } }
}

struct Scoreboard: View {
    @State private var score = 0
    @State private var scores: [Int] = []
    @State private var light = false
    var ink: Color { light ? Color.black : Color.white }
    var accent: Color { light ? Color.blue : Color.mint }
    var sky: Color {
        light ? Color(red: 0.91, green: 0.95, blue: 1)
              : Color(red: 0.07, green: 0.11, blue: 0.19)
    }

    var body: some View {
        ZStack {
            sky.ignoresSafeArea()
            VStack(spacing: 12) {
                HStack {
                    Text("R O U N D S").font(.headline)
                    Spacer()
                    Button(light ? "Dark mode" : "Light mode") { light.toggle() }
                        .foregroundColor(accent)
                }
                Text("\(score)").font(.system(size: 62, weight: .bold, design: .rounded))
                Button(action: { if scores.count < 3 { score += 1 } }) {
                    Text("+   Add point").bold().frame(width: 264, height: 46)
                        .background(accent).foregroundColor(light ? .white : .black)
                        .cornerRadius(15)
                }.disabled(scores.count == 3)
                Button(scores.count == 3 ? "3 of 3   ·   Complete" : "Save round") {
                    if scores.count < 3 {
                        scores.append(score)
                        score = 0
                    }
                }.frame(width: 264, height: 38)
                    .background(ink.opacity(0.09)).cornerRadius(12)
                    .disabled(scores.count == 3)
                VStack(spacing: 5) {
                    row(1)
                    row(2)
                    row(3)
                }
                HStack {
                    Button("Undo") {
                        if !scores.isEmpty { score = scores.removeLast() }
                    }.disabled(scores.isEmpty)
                    Spacer()
                    Button("Reset") { scores = []; score = 0 }
                }.foregroundColor(accent).frame(height: 32)
            }.frame(width: 264).foregroundColor(ink)
        }
    }

    func row(_ number: Int) -> some View {
        HStack {
            Text("Round \(number)").opacity(0.72)
            Spacer()
            Text(scores.count >= number ? "\(scores[number - 1]) pts" : "—").bold()
        }.padding(.horizontal, 14).frame(height: 32)
            .background(ink.opacity(0.06)).cornerRadius(9)
    }
}
