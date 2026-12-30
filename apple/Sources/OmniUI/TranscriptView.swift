import SwiftUI

struct TranscriptView: View {
    let lines: [CallModel.Line]
    let isLive: Bool

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 14) {
                ForEach(lines) { LineView(line: $0) }
            }
            .padding(16)
        }
        .defaultScrollAnchor(.bottom)
        .overlay {
            if lines.isEmpty, isLive {
                ContentUnavailableView(
                    "Say something", systemImage: "waveform",
                    description: Text("Speak at any time, even while the model is talking."))
            }
        }
    }
}

private struct LineView: View {
    let line: CallModel.Line
    @State private var isExpanded = false

    private var isTyped: Bool { line.kind == .typed || line.kind == .refused }

    var body: some View {
        VStack(alignment: isTyped ? .trailing : .leading, spacing: 4) {
            Text(line.text)
                .textSelection(.enabled)
                .foregroundStyle(line.kind == .interrupted ? .secondary : .primary)
                .lineLimit(line.kind == .interrupted && !isExpanded ? 3 : nil)
                .padding(.horizontal, isTyped ? 12 : 0)
                .padding(.vertical, isTyped ? 8 : 0)
                .background {
                    if isTyped {
                        RoundedRectangle(cornerRadius: 14).fill(.tint.opacity(0.18))
                    }
                }
            if line.kind == .interrupted {
                HStack(spacing: 6) {
                    Text("Interrupted, so you may not have heard all of this.")
                    Button(isExpanded ? "Show less" : "Show all") { isExpanded.toggle() }
                        .buttonStyle(.plain)
                        .foregroundStyle(.tint)
                }
                .font(.caption)
                .foregroundStyle(.secondary)
            } else if line.kind == .refused {
                Label("Not sent", systemImage: "exclamationmark.circle")
                    .font(.caption)
                    .foregroundStyle(.red)
            }
        }
        .frame(maxWidth: .infinity, alignment: isTyped ? .trailing : .leading)
    }
}

extension [CallModel.Line] {
    static let interruptedStory: Self = [
        .init(
            id: "1", kind: .interrupted,
            text: """
                Ah, Kyoto. A traveler once arrived on a rainy autumn evening. The station was a \
                maze of wooden doors and paper lanterns, and the air smelled of rain on stone. \
                They got lost on purpose, because that is the only way to find the real city. \
                Behind a narrow alley, an old woman was sweeping leaves from the same steps she \
                had swept for forty years.
                """),
        .init(id: "2", kind: .completed, text: "Okay, stopping. What would you like to know?"),
    ]

    static let typedCorrection: Self =
        interruptedStory + [
            .init(id: "3", kind: .typed, text: "Change my destination to Osaka."),
            .init(
                id: "4", kind: .speaking,
                text: "You're heading to Osaka now, and you're getting there by train."),
        ]
}

#Preview("Voice interruption") {
    CallView(model: .sample(.live(since: .now - 34), lines: .interruptedStory))
        .frame(width: 460, height: 560)
}

#Preview("Typed correction") {
    CallView(model: .sample(.live(since: .now - 71), lines: .typedCorrection))
        .frame(width: 460, height: 560)
}

#Preview("Text unavailable") {
    CallView(
        model: .sample(
            .live(since: .now - 5), backend: .qwen3Vad(address: "wss://omni.example.com"),
            textUnavailable: .unverified)
    )
    .frame(width: 460, height: 560)
}
