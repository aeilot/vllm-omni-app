import Foundation
import Observation
import OmniAudio
import OmniCore

/// What the interface shows about a call, and what the user can do in it.
@MainActor @Observable
public final class CallModel {
    enum Phase: Equatable {
        /// Choosing whom to call.
        case idle
        case connecting
        case live(since: Date)
        /// Over, with the conversation still on screen.
        case ended
    }

    struct Line: Identifiable, Equatable {
        enum Kind: Equatable {
            case typed
            case refused
            case speaking
            case completed
            /// The words ran ahead of the voice, so some went unheard.
            case interrupted
        }

        let id: String
        var kind: Kind
        var text: String
    }

    private(set) var phase = Phase.idle
    private(set) var backend = Backend.fishRealtime
    private(set) var lines: [Line] = []
    /// Why text cannot be typed, once the call is live.
    private(set) var textUnavailable: TextUnavailable?
    private(set) var isMuted = false
    /// The timing of the last call, once it is over. It has nothing that was said.
    private(set) var trace: CallTrace?
    /// Something the user should know, in a sentence.
    var notice: String?

    private var call: Call?
    /// Why the app hung up on its own.
    private var reasonForHangingUp: String?
    private let connect: (Backend, String?) throws -> Call

    public convenience init() {
        self.init { backend, apiKey in
            Call(try Conversation.connect(backend: backend, options: Options(), apiKey: apiKey))
        }
    }

    init(connect: @escaping (Backend, String?) throws -> Call) {
        self.connect = connect
    }

    var isLive: Bool {
        if case .live = phase { true } else { false }
    }

    /// Whether a call is being made or held, and may cost money.
    var isInCall: Bool { call != nil }

    /// Whether the model is audible right now. Read it as often as needed.
    var isModelSpeaking: Bool { call?.audio.isPlaying ?? false }
    var microphoneLevel: Float { isMuted ? 0 : call?.audio.microphoneLevel ?? 0 }

    // MARK: What the user does

    func start(_ backend: Backend, apiKey: String?) {
        guard phase == .idle || phase == .ended else { return }
        self.backend = backend
        lines = []
        trace = nil
        notice = nil
        reasonForHangingUp = nil
        isMuted = false
        textUnavailable = nil
        do {
            let call = try connect(backend, apiKey)
            self.call = call
            phase = .connecting
            Task { await follow(call) }
        } catch {
            phase = .idle
            notice = explain(error)
        }
    }

    /// Pass a reason if it was not the user who asked for it.
    func hangUp(because reason: String? = nil) {
        reasonForHangingUp = reason
        call?.conversation.close()
    }

    func toggleMute() {
        guard let call else { return }
        isMuted.toggle()
        call.conversation.setMuted(muted: isMuted)
    }

    func stopReply() {
        call?.conversation.stopReply()
    }

    /// Returns whether there was something to send and a way to send it.
    func send(_ text: String) -> Bool {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isLive, textUnavailable == nil, !text.isEmpty, let call else { return false }
        lines.append(Line(id: UUID().uuidString, kind: .typed, text: text))
        call.conversation.sendText(text: text, wantsAnswer: true)
        return true
    }

    /// Goes back to choosing whom to call.
    func dismiss() {
        guard phase == .ended else { return }
        phase = .idle
        lines = []
        trace = nil
        notice = nil
    }

    // MARK: What happens in the call

    private func follow(_ call: Call) async {
        // The audio must not wait for the interface, so the call runs elsewhere.
        let (events, show) = AsyncStream.makeStream(of: Event.self)
        let running = Task.detached {
            defer { show.finish() }
            try await call.run { show.yield($0) }
        }
        for await event in events { handle(event) }
        if case .failure(let error) = await running.result { notice = explain(error) }
        for index in lines.indices where lines[index].kind == .speaking {
            lines[index].kind = .interrupted
        }
        if isLive { trace = await CallTrace(of: call, with: backend) }
        self.call = nil
        // A call that never began has nothing to look back on.
        phase = isLive ? .ended : .idle
    }

    private func handle(_ event: Event) {
        switch event {
        case .ready(let unavailable):
            textUnavailable = unavailable
            phase = .live(since: .now)
        case .replyText(let id, let text):
            if let index = lines.lastIndex(where: { $0.id == id }) {
                lines[index].text += text
            } else {
                lines.append(Line(id: id, kind: .speaking, text: text))
            }
        case .replyCompleted(let id):
            close(id, as: .completed)
        case .replyInterrupted(let id):
            close(id, as: .interrupted)
        case .textRejected(let reason):
            if let index = lines.lastIndex(where: { $0.kind == .typed }) {
                lines[index].kind = .refused
            }
            notice = explain(reason)
        case .serverProblem(let error):
            notice = "The server reported a problem: \(error.message)"
        case .ended(let end):
            notice = explain(end) ?? reasonForHangingUp
        case .textAccepted, .irregularity, .play, .finish, .stop, .decode:
            break
        }
    }

    private func close(_ id: String, as kind: Line.Kind) {
        if let index = lines.lastIndex(where: { $0.id == id }) { lines[index].kind = kind }
    }
}

extension CallModel {
    /// A fixed state for previews. Nothing is connected.
    static func sample(
        _ phase: Phase, backend: Backend = .fishRealtime, lines: [Line] = [],
        textUnavailable: TextUnavailable? = nil, notice: String? = nil, trace: CallTrace? = nil
    ) -> CallModel {
        let model = CallModel()
        model.phase = phase
        model.backend = backend
        model.lines = lines
        model.textUnavailable = textUnavailable
        model.notice = notice
        model.trace = trace
        return model
    }
}
