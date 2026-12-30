import OmniCore
import SwiftUI

struct CallView: View {
    @Bindable var model: CallModel
    @State private var draft = ""
    @State private var isSavingTrace = false

    var body: some View {
        VStack(spacing: 0) {
            header.padding(.horizontal, 16).padding(.vertical, 10)
            Divider()
            TranscriptView(lines: model.lines, isLive: model.isLive)
            VStack(spacing: 12) {
                if let notice = model.notice {
                    NoticeView(text: notice) { model.notice = nil }
                }
                if model.phase == .ended {
                    ending
                } else {
                    composer
                    controls
                }
            }
            .padding(16)
        }
    }

    private var ending: some View {
        VStack(spacing: 10) {
            Button("New Call") { model.dismiss() }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .keyboardShortcut(.defaultAction)
            if let trace = model.trace {
                Button("Save Trace…") { isSavingTrace = true }
                    .fileExporter(
                        isPresented: $isSavingTrace, document: trace, contentType: .json,
                        defaultFilename: trace.fileName
                    ) { result in
                        if case .failure(let error) = result {
                            model.notice =
                                "The trace could not be saved. \(error.localizedDescription)"
                        }
                    }
                Text("When things happened in this call, without anything that was said.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
        }
    }

    private var header: some View {
        HStack {
            VStack(alignment: .leading, spacing: 2) {
                Text(model.backend.name).font(.headline)
                Text(model.backend.server).font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            switch model.phase {
            case .idle: EmptyView()
            case .connecting:
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text("Connecting").foregroundStyle(.secondary)
                }
            case .live(let since):
                Text(since, style: .timer)
                    .monospacedDigit()
                    .accessibilityLabel("Call time")
            case .ended: Text("Call ended").foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder private var composer: some View {
        if model.isLive, let reason = model.textUnavailable {
            Label(explain(reason), systemImage: "keyboard")
                .font(.callout)
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, alignment: .leading)
        } else {
            HStack {
                TextField("Message", text: $draft, prompt: Text("Type instead of speaking"))
                    .textFieldStyle(.roundedBorder)
                    .onSubmit(send)
                Button("Send", systemImage: "arrow.up.circle.fill", action: send)
                    .labelStyle(.iconOnly)
                    .buttonStyle(.plain)
                    .font(.title2)
                    .foregroundStyle(.tint)
                    .disabled(draft.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            .disabled(!model.isLive)
        }
    }

    #if os(macOS)
        private var controls: some View {
            HStack(spacing: 12) {
                if model.isLive { ActivityView(model: model) }
                Spacer()
                muteButton
                stopButton
                hangUpButton
            }
            .controlSize(.large)
        }
    #else
        /// A phone is too narrow for one row.
        private var controls: some View {
            VStack(spacing: 14) {
                if model.isLive { ActivityView(model: model) }
                HStack(spacing: 10) {
                    muteButton.buttonStyle(.bordered)
                    stopButton.buttonStyle(.bordered)
                    hangUpButton
                }
                .labelStyle(StackedLabelStyle())
            }
        }
    #endif

    private var muteButton: some View {
        Button(
            model.isMuted ? "Unmute" : "Mute",
            systemImage: model.isMuted ? "mic.slash.fill" : "mic.fill",
            action: model.toggleMute
        )
        .keyboardShortcut("m", modifiers: [.command, .shift])
        .disabled(!model.isLive)
        .help("Stop sending your voice. The call goes on.")
    }

    private var stopButton: some View {
        Button("Stop", systemImage: "stop.fill", action: model.stopReply)
            .keyboardShortcut(".")
            .disabled(!model.isLive)
            .help("Stop what the model is saying")
    }

    private var hangUpButton: some View {
        Button("Hang Up", systemImage: "phone.down.fill", role: .destructive) {
            model.hangUp()
        }
        .buttonStyle(.borderedProminent)
        .tint(.red)
    }

    private func send() {
        if model.send(draft) { draft = "" }
    }
}

#if os(iOS)
    /// Equal, thumb-sized buttons with the title below the symbol.
    private struct StackedLabelStyle: LabelStyle {
        func makeBody(configuration: Configuration) -> some View {
            VStack(spacing: 4) {
                configuration.icon.font(.title3).frame(height: 24)
                configuration.title.font(.caption).lineLimit(1).minimumScaleFactor(0.7)
            }
            .frame(maxWidth: .infinity)
        }
    }
#endif

/// Shows the user's voice and the model's side by side, since both can be
/// active at once.
private struct ActivityView: View {
    let model: CallModel

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1 / 15)) { _ in
            let speaking = model.isModelSpeaking
            HStack(spacing: 10) {
                Image(systemName: model.isMuted ? "mic.slash.fill" : "mic.fill")
                    .foregroundStyle(model.isMuted ? .red : .secondary)
                LevelMeter(level: model.microphoneLevel)
                Image(systemName: speaking ? "speaker.wave.2.fill" : "speaker.fill")
                    .foregroundStyle(speaking ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                    .frame(width: 22, alignment: .leading)
            }
            .accessibilityElement()
            .accessibilityLabel(
                (model.isMuted ? "Microphone muted" : "Microphone on")
                    + (speaking ? ", model speaking" : ""))
        }
    }
}

private struct LevelMeter: View {
    let level: Float
    private let bars = 6

    var body: some View {
        // Speech sits between about -50 and -10 dB.
        let decibels = 20 * log10(max(level, 1e-5))
        let lit = Int(((decibels + 50) / 40 * Float(bars)).rounded(.up))
        HStack(spacing: 2) {
            ForEach(0..<bars, id: \.self) { bar in
                Capsule()
                    .fill(bar < lit ? AnyShapeStyle(.green) : AnyShapeStyle(.quaternary))
                    .frame(width: 4, height: 14)
            }
        }
    }
}
