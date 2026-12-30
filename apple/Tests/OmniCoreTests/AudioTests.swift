import AVFAudio
import AudioToolbox
import Foundation
import OmniCore
import Testing

@testable import OmniAudio

private let a = PlaybackId(responseId: "A", generation: 0)
private let b = PlaybackId(responseId: "B", generation: 1)

@Suite struct PlaybackQueueTests {
    private let queue = PlaybackQueue(sampleRate: 24_000, cushion: 100)

    private func render(_ frames: Int) -> [Float] {
        var output = [Float](repeating: .nan, count: frames)
        output.withUnsafeMutableBufferPointer { queue.render(into: $0) }
        return output
    }

    private func level(_ level: Float, _ frames: Int) -> [Float] {
        Array(repeating: level, count: frames)
    }

    private func heard(_ frames: UInt64) -> Rendered {
        Rendered(frames: frames, sampleRate: 24_000)
    }

    @Test func aReplyWaitsForItsCushion() {
        queue.play(a, level(0.1, 60))
        #expect(render(10) == level(0, 10))
        #expect(queue.report() == nil)
        queue.play(a, level(0.2, 60))
        #expect(render(70) == level(0.1, 60) + level(0.2, 10))
        #expect(queue.report() == .progress(a, heard(70)))
        #expect(queue.report() == nil, "nothing changed")
    }

    @Test func aShortReplyPlaysOnceItIsComplete() {
        queue.play(a, level(0.1, 60))
        queue.finish(a)
        #expect(render(100) == level(0.1, 60) + level(0, 40))
        #expect(queue.report() == .ended(a, heard(60)))
        #expect(queue.report() == nil, "reported twice")
        #expect(queue.underruns == 0)
    }

    @Test func stoppingCountsOnlyWhatWasPlayed() {
        queue.play(a, level(0.1, 1000))
        _ = render(128)
        #expect(queue.stop(a) == heard(128))
        #expect(queue.stop(a) == nil, "reported twice")
        #expect(render(100) == level(0, 100))
        #expect(queue.report() == nil)

        queue.play(b, level(0.2, 200))
        #expect(queue.stop(a) == nil, "a late stop hit the next reply")
        queue.finish(a)
        #expect(render(200) == level(0.2, 200))
        #expect(queue.report() == .progress(b, heard(200)))
    }

    @Test func runningDryRebuildsTheCushion() {
        queue.play(a, level(0.1, 100))
        #expect(render(120) == level(0.1, 100) + level(0, 20))
        #expect(queue.underruns == 0, "it may have been the end")
        queue.play(a, level(0.2, 50))
        #expect(queue.underruns == 1)
        #expect(render(10) == level(0, 10))
        queue.play(a, level(0.2, 50))
        #expect(render(100) == level(0.2, 100))
        queue.finish(a)
        #expect(queue.report() == .ended(a, heard(200)))
        #expect(queue.underruns == 1)
    }
}

@Suite struct ResamplerTests {
    /// Batches grow when the app is held up, and nothing may go missing then.
    @Test(arguments: [(48_000.0, 16_000.0), (44_100, 16_000), (24_000, 48_000)])
    func theBatchSizeDoesNotChangeTheSound(from: Double, to: Double) throws {
        let sound = (0..<24_000).map { 0.5 * Float(sin(2 * .pi * 440 * Double($0) / from)) }
        func convert(by size: Int) throws -> [Float] {
            let resampler = try #require(Resampler(from: from, to: to))
            return stride(from: 0, to: sound.count, by: size).flatMap {
                resampler.convert(Array(sound[$0..<min($0 + size, sound.count)]))
            }
        }
        let expected = try convert(by: 480)
        #expect(abs(Double(expected.count) - Double(sound.count) * to / from) < 100)
        for size in [100, 960, 4096, 4800, 6000, 9600, 24_000] {
            let converted = try convert(by: size)
            #expect(abs(converted.count - expected.count) <= 2, "batches of \(size)")
            let error = zip(converted, expected).map { abs($0 - $1) }.max() ?? 1
            #expect(error < 0.001, "batches of \(size)")
        }
    }
}

@Suite(.timeLimit(.minutes(1)))
struct VoiceAudioTests {
    /// The whole path, with an audio engine that renders on demand.
    @Test func anInterruptionSilencesTheSpeakerAndCountsWhatWasHeard() async throws {
        let server = try await LocalServer()
        let conversation = try Conversation.connect(
            backend: .qwen3Vad(address: server.address), options: Options(), apiKey: nil)
        let peer = await server.accept()
        let call = Call(conversation, audio: VoiceAudio(device: .offline))
        let (shown, show) = AsyncStream.makeStream(of: Event.self)
        let running = Task {
            defer { show.finish() }
            try await call.run { show.yield($0) }
        }
        var events = shown.makeAsyncIterator()
        try await peer.openSession()
        #expect(await events.next() == .ready(textUnavailable: .unverified))

        // Reply A plays for half a second before the user speaks.
        let tone = { (level: Int16, frames: Int) in
            AudioBatch(samples: Array(repeating: level, count: frames), sampleRate: 24_000).data
        }
        try await peer.sendAudio("A", tone(8192, 24_000))
        #expect(try await firstSound(call.audio) > 0.2)
        var played = 0
        while played < 24_000 {
            played += try call.audio.renderOffline(2400).count
        }
        try await peer.send(["type": "input_audio_buffer.speech_started"])
        #expect(await events.next() == .replyInterrupted(responseId: "A"))
        var ack = try #require(await peer.receive())
        while ack["type"] != "playback.ack" { ack = try #require(await peer.receive()) }
        #expect(ack["response_id"] == "A")
        #expect((490...530).contains(try #require(ack.number("played_ms"))))
        // The converter to 48 kHz may still hold a few samples.
        _ = try call.audio.renderOffline(480)
        #expect(try call.audio.renderOffline(4096).allSatisfy { $0 == 0 })

        // Reply B is shorter than the cushion and still plays to its end.
        try await peer.sendAudio("B", tone(-8192, 1200))
        try await peer.send([
            "type": "response.done", "response": ["id": "B", "status": "completed"],
        ])
        #expect(try await firstSound(call.audio) < -0.2)
        _ = try call.audio.renderOffline(4096)
        #expect(await events.next() == .replyCompleted(responseId: "B"))
        ack = try #require(await peer.receive())
        while ack["type"] != "playback.ack" { ack = try #require(await peer.receive()) }
        #expect(ack["response_id"] == "B")
        #expect(ack.number("played_ms") == 50)

        conversation.close()
        await peer.confirmClose()
        #expect(await events.next() == .ended(end: .closedByUser))
        try await running.value

        // Only the interrupted reply was stopped, and the trace says how fast.
        let trace = try #require(
            try JSONSerialization.jsonObject(with: Data(conversation.trace().utf8))
                as? [[String: Any]])
        let ends = trace.filter { $0["event"] as? String == "playback_ended" }
        #expect(ends.map { $0["reply"] as? String } == ["r1", "r2"])
        #expect((490...530).contains(ends[0]["heard_ms"] as? Int ?? 0))
        #expect((0..<1000).contains(ends[0]["queue_clear_ms"] as? Double ?? -1))
        #expect(ends[1]["queue_clear_ms"] == nil)
        #expect(await call.audio.outputLatency() == nil, "there is no device")
    }

    /// Renders until something is heard. Returns the loudest sample.
    private func firstSound(_ audio: VoiceAudio) async throws -> Float {
        while true {
            let output = try audio.renderOffline(256)
            if let loudest = output.max(by: { abs($0) < abs($1) }), abs(loudest) > 0.2 {
                return loudest
            }
            try await Task.sleep(for: .milliseconds(1))
        }
    }

    @Test func theMicrophoneArrivesAtTheRequestedRate() async throws {
        let audio = VoiceAudio(device: .offline)
        let (batches, heard) = AsyncStream.makeStream(of: AudioBatch.self)
        try await audio.start(
            captureRate: 16_000,
            handlers: .init(
                captured: { heard.yield($0) }, progressed: { _, _ in }, ended: { _, _ in },
                failed: { _ in }))
        defer { audio.close() }

        // A quarter of a second of a 440 Hz tone.
        let tone = (0..<12_000).map { 0.5 * Float(sin(2 * .pi * 440 * Double($0) / 48_000)) }
        for start in stride(from: 0, to: tone.count, by: 480) {
            audio.hearOffline(Array(tone[start..<start + 480]))
        }
        var samples: [Int16] = []
        for await batch in batches {
            #expect(batch.sampleRate == 16_000)
            samples += batch.samples
            if samples.count >= 3900 { break }
        }
        #expect(samples.count <= 4000)
        // The filter rings faintly before the tone begins.
        let steady = samples[100..<3700]
        let crossings = zip(steady, steady.dropFirst()).count { $0 < 0 && $1 >= 0 }
        #expect((98...100).contains(crossings), "440 Hz for 225 ms")
        #expect((16_000...16_800).contains(samples.max()!))
    }

    #if os(macOS)
        /// Initializes the real devices without starting them, so it neither
        /// listens nor plays. Machines without a microphone skip it.
        @Test(
            .enabled(if: Self.hasMicrophone()),
            arguments: [false, true])
        func theDevicesAcceptTheirFormats(echoCancellation: Bool) throws {
            let audio = VoiceAudio(echoCancellation: echoCancellation)
            let engine = try audio.makeEngine()
            // The unit does not keep its engine alive.
            try withExtendedLifetime(engine) {
                let unit = try #require(engine.outputNode.audioUnit)
                #expect(AudioUnitInitialize(unit) == noErr)
                AudioUnitUninitialize(unit)
            }
        }

        private static func hasMicrophone() -> Bool {
            let engine = AVAudioEngine()
            return withExtendedLifetime(engine) {
                engine.inputNode.outputFormat(forBus: 0).channelCount > 0
            }
        }
    #endif

    @Test func closingStopsTheMicrophone() async throws {
        let audio = VoiceAudio(device: .offline)
        let (batches, heard) = AsyncStream.makeStream(of: AudioBatch.self)
        try await audio.start(
            captureRate: 24_000,
            handlers: .init(
                captured: { heard.yield($0) }, progressed: { _, _ in }, ended: { _, _ in },
                failed: { _ in }))
        audio.close()
        audio.hearOffline(Array(repeating: 0.5, count: 4800))
        try await Task.sleep(for: .milliseconds(100))
        heard.finish()
        for await _ in batches { Issue.record("heard something after closing") }
    }

    @Test func aFullMicrophoneBufferKeepsWhatItHas() {
        let buffer = MicrophoneBuffer(capacity: 5)
        let write = { (samples: [Float]) in samples.withUnsafeBufferPointer { buffer.write($0) } }
        write([1, 2, 3])
        #expect(buffer.read() == [1, 2, 3])
        write([4, 5, 6, 7])
        write([8, 9])
        #expect(buffer.read() == [4, 5, 6, 7, 8])
        #expect(buffer.read() == [])
    }

    @Test func samplesOutOfRangeAreClamped() {
        #expect(Int16(clamping: Float(2)) == .max)
        #expect(Int16(clamping: Float(-2)) == .min)
        #expect(Int16(clamping: Float.nan) == 0)
        #expect(Int16(clamping: Float(pcm: 12_345)) == 12_345)
    }
}
