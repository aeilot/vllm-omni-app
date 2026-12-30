import OmniCore
import os

/// A conversation held through the microphone and the speaker.
public final class Call: Sendable {
    /// For typing, muting, stopping a reply and hanging up.
    public let conversation: Conversation
    public let audio: VoiceAudio
    private let failure = OSAllocatedUnfairLock<(any Error)?>(initialState: nil)

    public init(_ conversation: Conversation, audio: VoiceAudio = VoiceAudio()) {
        self.conversation = conversation
        self.audio = audio
    }

    /// Holds the conversation until it ends. The microphone turns on when the
    /// server is ready. Call this once.
    ///
    /// `show` gets every event that is not about playing audio, in order. Throws
    /// if the microphone or the speaker cannot be used.
    public func run(show: (Event) -> Void) async throws {
        defer {
            audio.close()
            conversation.close()
        }
        for await event in conversation.events {
            switch event {
            case .ready:
                try await startAudio()
                show(event)
            case .play(let id, let batch):
                audio.play(id, batch)
            case .finish(let id):
                audio.finish(id)
            case .stop(let id):
                if let rendered = audio.stop(id) {
                    conversation.reportEnded(id: id, rendered: rendered)
                }
            case .decode(let id, _, _):
                // The current backends send PCM. The core reports the loss.
                conversation.finishDecoding(id: id, audio: nil)
            default:
                show(event)
            }
        }
        if let error = failure.withLock({ $0 }) { throw error }
    }

    private func startAudio() async throws {
        let conversation = conversation
        let failure = failure
        try await audio.start(
            captureRate: conversation.inputSampleRate(),
            handlers: .init(
                captured: { conversation.sendAudio(audio: $0) },
                progressed: { conversation.reportProgress(id: $0, rendered: $1) },
                ended: { conversation.reportEnded(id: $0, rendered: $1) },
                failed: { error in
                    failure.withLock { $0 = error }
                    conversation.close()
                }))
    }
}
