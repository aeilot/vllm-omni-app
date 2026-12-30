import Foundation
import OmniCore
import Testing

@testable import OmniAudio
@testable import OmniUI

@MainActor
@Suite(.timeLimit(.minutes(1)))
struct CallModelTests {
    /// Uses the audio engine that renders on demand, so no microphone is needed.
    private let model = CallModel { backend, apiKey in
        Call(
            try Conversation.connect(backend: backend, options: Options(), apiKey: apiKey),
            audio: VoiceAudio(device: .offline))
    }

    private func until(_ condition: () -> Bool) async throws {
        while !condition() { try await Task.sleep(for: .milliseconds(2)) }
    }

    private func openQwen() async throws -> (LocalServer, LocalServer.Peer) {
        let server = try await LocalServer()
        model.start(.qwen3Vad(address: server.address), apiKey: nil)
        #expect(model.phase == .connecting)
        let peer = await server.accept()
        try await peer.openSession()
        try await until { model.isLive }
        return (server, peer)
    }

    private func words(_ id: String, _ text: String) -> LocalServer.Message {
        ["type": "response.output_audio_transcript.delta", "response_id": id, "delta": text]
    }

    @Test func theTranscriptTellsInterruptedRepliesApart() async throws {
        let (server, peer) = try await openQwen()
        defer { withExtendedLifetime(server) {} }
        try await peer.send(["type": "response.created", "response": ["id": "A"]])
        try await peer.send(words("A", "Kyoto is "))
        try await peer.send(words("A", "old."))
        try await until { model.lines.first?.text == "Kyoto is old." }
        #expect(model.lines.map(\.kind) == [.speaking])

        try await peer.send(["type": "input_audio_buffer.speech_started"])
        try await peer.send(["type": "response.created", "response": ["id": "B"]])
        try await peer.send(words("B", "Okay."))
        try await peer.send([
            "type": "response.done", "response": ["id": "B", "status": "completed"],
        ])
        try await until { model.lines.last?.kind == .completed }
        #expect(model.lines.map(\.kind) == [.interrupted, .completed])
        #expect(model.lines.map(\.text) == ["Kyoto is old.", "Okay."])
    }

    @Test func hangingUpKeepsTheTranscriptUntilItIsDismissed() async throws {
        let (server, peer) = try await openQwen()
        defer { withExtendedLifetime(server) {} }
        try await peer.send(["type": "response.created", "response": ["id": "A"]])
        try await peer.send(words("A", "Kyoto"))
        try await until { !model.lines.isEmpty }
        model.hangUp()
        await peer.confirmClose()
        try await until { model.phase == .ended }
        #expect(model.notice == nil)
        #expect(model.lines.map(\.kind) == [.interrupted], "it was cut off")
        model.dismiss()
        #expect(model.phase == .idle)
        #expect(model.lines.isEmpty)
    }

    @Test func aTraceSaysWhenButNotWhat() async throws {
        let (server, peer) = try await openQwen()
        defer { withExtendedLifetime(server) {} }
        try await peer.send(["type": "response.created", "response": ["id": "secret-id"]])
        try await peer.send(words("secret-id", "secret words"))
        try await until { !model.lines.isEmpty }
        try await peer.send(["type": "input_audio_buffer.speech_started"])
        try await until { model.lines.first?.kind == .interrupted }
        #expect(model.trace == nil, "the call is not over")
        model.hangUp()
        await peer.confirmClose()
        try await until { model.phase == .ended }

        let trace = try #require(model.trace)
        let text = String(decoding: trace.json, as: UTF8.self)
        #expect(!text.contains("secret"))
        #expect(!text.contains("localhost") && !text.contains("127.0.0.1"))
        #expect(!trace.fileName.contains(":"))
        let content = try #require(
            try JSONSerialization.jsonObject(with: trace.json) as? [String: Any])
        #expect(
            Set(content.keys) == ["backend", "date", "device", "events", "os", "player"])
        #expect(content["backend"] as? String == "Qwen3-Omni, vLLM-Omni")
        let player = try #require(content["player"] as? [String: Any])
        #expect(player["buffer_ms"] as? Double ?? 0 > 0)
        #expect(player["output_latency_ms"] == nil, "an unknown delay is not zero")
        let events = try #require(content["events"] as? [[String: Any]])
        let names = events.compactMap { $0["event"] as? String }
        #expect(names == ["connected", "ready", "reply_interrupted", "hang_up", "ended"])
        #expect(events[2]["reply"] as? String == "r1")

        model.dismiss()
        #expect(model.trace == nil)
    }

    @Test func hangingUpForTheUserSaysWhy() async throws {
        let (server, peer) = try await openQwen()
        defer { withExtendedLifetime(server) {} }
        #expect(model.isInCall)
        model.hangUp(because: "You left.")
        await peer.confirmClose()
        try await until { !model.isInCall }
        #expect(model.phase == .ended)
        #expect(model.notice == "You left.")
    }

    @Test func textIsSentOnlyWhereTheServerTakesIt() async throws {
        let (qwen, _) = try await openQwen()
        defer { withExtendedLifetime(qwen) {} }
        #expect(model.textUnavailable == .unverified)
        #expect(!model.send("hello"))
        #expect(model.lines.isEmpty)

        let other = CallModelTests()
        let server = try await LocalServer()
        #expect(!other.model.send("too early"))
        other.model.start(.miniCpmNative(address: server.address), apiKey: nil)
        let peer = await server.accept()
        try await peer.openSession(["capabilities": ["input_modes": ["append_text"]]])
        try await other.until { other.model.isLive }
        #expect(!other.model.send("  \n"))
        #expect(other.model.send(" Osaka "))
        #expect(other.model.lines.map(\.text) == ["Osaka"])
        var sent = await peer.receive()
        while let event = sent, event["type"] != "input.text.append" { sent = await peer.receive() }
        #expect(sent?["text"] == "Osaka")
    }

    @Test func mutingShowsAndStartsOverWithEachCall() async throws {
        let (server, _) = try await openQwen()
        defer { withExtendedLifetime(server) {} }
        model.toggleMute()
        #expect(model.isMuted)
        #expect(model.microphoneLevel == 0)
        model.toggleMute()
        #expect(!model.isMuted)
    }

    @Test func aCallThatNeverBeganGoesBackWithAReason() async throws {
        model.start(.qwen3Vad(address: "nowhere"), apiKey: nil)
        #expect(model.phase == .idle)
        #expect(try #require(model.notice).contains("address"))

        // Nothing listens on this port.
        model.start(.qwen3Vad(address: "ws://127.0.0.1:1"), apiKey: nil)
        #expect(model.phase == .connecting)
        #expect(model.notice == nil)
        try await until { model.phase == .idle }
        #expect(try #require(model.notice).contains("could not be reached"))
    }

    @Test func aRefusedKeyIsExplained() {
        let end = SessionEnd.disconnected(.unreachable(detail: "HTTP error: 401 Unauthorized"))
        #expect(explain(end) == "The server did not accept the API key.")
        let port = SessionEnd.disconnected(.unreachable(detail: "no route to 10.0.0.1:4010"))
        #expect(explain(port)?.contains("could not be reached") == true)
    }

    #if os(macOS)
        /// Uses a name of its own and leaves nothing behind.
        @Test func keysAreKeptPerServer() throws {
            let keys = KeyStore(service: "vllm-omni-test-\(UUID().uuidString)")
            defer { try? keys.remove(for: "a") }
            #expect(!keys.hasKey(for: "a"))
            #expect(try keys.key(for: "a") == nil)
            try keys.save("first", for: "a")
            try keys.save("second", for: "a")
            #expect(try keys.key(for: "a") == "second")
            #expect(!keys.hasKey(for: "b"))
            try keys.remove(for: "a")
            #expect(!keys.hasKey(for: "a"))
        }
    #endif
}
