import Foundation
import OmniCore
import Testing

private let second = 24_000

private func tone(_ level: Int16, frames: Int = second) -> AudioBatch {
    AudioBatch(samples: Array(repeating: level, count: frames), sampleRate: 24_000)
}

@Suite(.timeLimit(.minutes(1)))
struct ConversationTests {
    /// A Qwen conversation whose server detects speech.
    private func qwen() async throws -> (Conversation, LocalServer, LocalServer.Peer) {
        let server = try await LocalServer()
        let conversation = try Conversation.connect(
            backend: .qwen3Vad(address: server.address), options: Options(), apiKey: nil)
        let peer = await server.accept()
        try await peer.openSession()
        #expect(await conversation.nextEvent() == .ready(textUnavailable: .unverified))
        return (conversation, server, peer)
    }

    /// The first integration check in docs/modules.md.
    @Test func anInterruptionReachesThePlayerAndBack() async throws {
        let (conversation, server, peer) = try await qwen()
        defer { withExtendedLifetime(server) {} }
        var player = SimulatedPlayer()

        // Reply A plays, with a second chunk that the app has to decode.
        try await peer.sendAudio("A", tone(100).data)
        guard case .play(let a, let audio) = await conversation.nextEvent() else {
            Issue.record("expected reply A")
            return
        }
        player.play(a, audio)
        #expect(player.render(128) == Array(repeating: 100, count: 128))
        try await peer.sendAudio("A", Data("RIFF".utf8), format: "wav")
        guard case .decode(let chunk, "wav", _) = await conversation.nextEvent() else {
            Issue.record("expected a chunk to decode")
            return
        }
        #expect(chunk.playback == a)

        // The user speaks. The player stops and reports what was heard.
        try await peer.send(["type": "input_audio_buffer.speech_started"])
        #expect(await conversation.nextEvent() == .stop(id: a))
        let ended = player.end(a)
        let heard = try #require(ended)
        #expect(heard.frames == 128)
        conversation.reportEnded(id: a, rendered: heard)
        #expect(await conversation.nextEvent() == .replyInterrupted(responseId: "A"))
        let ack = try #require(await peer.receive())
        #expect(ack["type"] == "playback.ack")
        #expect(ack["response_id"] == "A")
        #expect(ack.number("played_ms") == 5)

        // Reply B starts, then the late decode of A arrives. Only B is heard.
        try await peer.sendAudio("B", tone(200, frames: 240).data)
        guard case .play(let b, let next) = await conversation.nextEvent() else {
            Issue.record("expected reply B")
            return
        }
        #expect(b.responseId == "B")
        #expect(b.generation != a.generation)
        player.play(b, next)
        conversation.finishDecoding(id: chunk, audio: tone(300))
        try await peer.sendAudio("A", tone(300).data)
        try await peer.send(["type": "response.output_audio.done", "response_id": "B"])
        #expect(await conversation.nextEvent() == .finish(id: b))
        #expect(player.render(second) == Array(repeating: 200, count: 240))

        try await peer.send([
            "type": "response.done", "response": ["id": "B", "status": "completed"],
        ])
        let endedB = player.end(b)
        conversation.reportEnded(id: b, rendered: try #require(endedB))
        #expect(await conversation.nextEvent() == .replyCompleted(responseId: "B"))
        #expect(await peer.receive()?.number("played_ms") == 10)
    }

    @Test func nothingIsUploadedWhileMuted() async throws {
        let (conversation, server, peer) = try await qwen()
        defer { withExtendedLifetime(server) {} }
        conversation.sendAudio(audio: tone(1, frames: 2))
        conversation.setMuted(muted: true)
        for _ in 0..<50 { conversation.sendAudio(audio: tone(2, frames: 2)) }
        conversation.setMuted(muted: false)
        conversation.sendAudio(audio: tone(3, frames: 2))
        conversation.close()

        var uploads: [AudioBatch] = []
        while let event = await peer.receive(), event["type"] != "session.close" {
            #expect(event["type"] == "input_audio_buffer.append")
            let data = try #require(event["audio"].flatMap { Data(base64Encoded: $0) })
            uploads.append(AudioBatch(data: data, sampleRate: 24_000))
        }
        #expect(uploads == [tone(1, frames: 2), tone(3, frames: 2)])
    }

    @Test func typedTextFollowsWhatTheServerOffers() async throws {
        let server = try await LocalServer()
        let conversation = try Conversation.connect(
            backend: .miniCpmNative(address: server.address), options: Options(), apiKey: nil)
        let peer = await server.accept()
        try await peer.openSession(["capabilities": ["input_modes": ["append_text"]]])
        #expect(await conversation.nextEvent() == .ready(textUnavailable: nil))
        conversation.sendText(text: "去大阪 🚄", wantsAnswer: false)
        let sent = try #require(await peer.receive())
        #expect(sent["type"] == "input.text.append")
        #expect(sent["text"] == "去大阪 🚄")

        let (other, otherServer, _) = try await qwen()
        defer { withExtendedLifetime(otherServer) {} }
        other.sendText(text: "hello", wantsAnswer: true)
        #expect(await other.nextEvent() == .textRejected(reason: .unverified))
    }

    @Test func eventsStopAfterTheEnd() async throws {
        let (conversation, server, peer) = try await qwen()
        defer { withExtendedLifetime(server) {} }
        conversation.close()
        #expect(await peer.receive()?["type"] == "session.close")
        try await peer.send(["type": "session.closed"])
        var events: [Event] = []
        for await event in conversation.events { events.append(event) }
        #expect(events == [.ended(end: .closedByUser)])
    }

    @Test func releasingAConversationHangsUp() async throws {
        let server = try await LocalServer()
        var conversation: Conversation? = try Conversation.connect(
            backend: .qwen3Vad(address: server.address), options: Options(), apiKey: nil)
        let peer = await server.accept()
        try await peer.openSession()
        #expect(await conversation?.nextEvent() == .ready(textUnavailable: .unverified))
        conversation = nil
        #expect(await peer.receive()?["type"] == "session.close")
    }

    @Test func anAPIKeyIsNotSentUnencrypted() async throws {
        let server = try await LocalServer()
        let conversation = try Conversation.connect(
            backend: .qwen3Vad(address: server.address), options: Options(), apiKey: "secret")
        guard case .ended(.disconnected(.unreachable(let detail))) = await conversation.nextEvent()
        else {
            Issue.record("expected a refusal")
            return
        }
        #expect(detail.contains("encrypted"))
        #expect(!detail.contains("secret"))
    }

    @Test func badSettingsAreRefusedAtOnce() {
        func connect(_ address: String, key: String? = nil) throws {
            _ = try Conversation.connect(
                backend: .qwen3Vad(address: address), options: Options(), apiKey: key)
        }
        #expect(throws: StartError.InvalidAddress) { try connect("nowhere") }
        #expect(throws: StartError.InsecureAddress) { try connect("ws://192.168.1.20:8099") }
        #expect(throws: StartError.AddressContainsCredentials) { try connect("wss://a:b@host") }
        #expect(throws: StartError.InvalidApiKey) { try connect("wss://host", key: " ") }
    }

    @Test func samplesSurviveTheRoundTrip() {
        let samples: [Int16] = [0, 1, -1, .max, .min]
        let batch = AudioBatch(samples: samples, sampleRate: 16_000)
        #expect(batch.data.count == 10)
        #expect(batch.samples == samples)
    }
}
