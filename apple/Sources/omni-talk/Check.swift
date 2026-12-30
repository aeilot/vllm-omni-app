import AVFAudio
import OmniAudio
import OmniCore
import os

/// Plays a recording twice and compares how loud the microphone hears it.
func check(recording path: String) async throws {
    let recording = try load(path)
    print("Stay quiet. This plays the recording twice, at the current volume.")
    print("1 of 2: without echo cancellation")
    let plain = try await measure(recording, echoCancellation: false)
    print("2 of 2: with echo cancellation")
    let cancelled = try await measure(recording, echoCancellation: true)

    func line(_ name: String, _ heard: Heard) {
        print(
            String(
                format: "%@  room %6.1f dB, while playing %6.1f dB, batches of %.0f ms, %d gaps",
                name, heard.room, heard.playing, heard.batch, heard.underruns))
    }
    line("without echo cancellation", plain)
    line("with echo cancellation   ", cancelled)
    print(String(format: "The echo is %.1f dB quieter.", plain.playing - cancelled.playing))
}

private enum CheckError: Error {
    case playbackNeverEnded
}

private struct Heard {
    let room: Double
    let playing: Double
    /// Average length of a batch in milliseconds.
    let batch: Double
    let underruns: Int
}

private func load(_ path: String) throws -> AudioBatch {
    let file = try AVAudioFile(
        forReading: URL(fileURLWithPath: path), commonFormat: .pcmFormatInt16, interleaved: true)
    let format = file.processingFormat
    guard format.channelCount == 1, file.length > 0,
        let buffer = AVAudioPCMBuffer(
            pcmFormat: format, frameCapacity: AVAudioFrameCount(file.length))
    else { Main.fail("\(path) is not a mono recording.") }
    try file.read(into: buffer)
    let samples = UnsafeBufferPointer(
        start: buffer.int16ChannelData![0], count: Int(buffer.frameLength))
    return AudioBatch(samples: Array(samples), sampleRate: UInt32(format.sampleRate))
}

private func measure(_ recording: AudioBatch, echoCancellation: Bool) async throws -> Heard {
    let audio = VoiceAudio(echoCancellation: echoCancellation)
    // Only the loudness is kept.
    let batches = OSAllocatedUnfairLock<[(power: Double, count: Int)]>(initialState: [])
    let (ended, end) = AsyncThrowingStream.makeStream(of: Void.self)
    try await audio.start(
        captureRate: 24_000,
        handlers: .init(
            captured: { batch in
                let samples = batch.samples
                let power = samples.reduce(0) { $0 + pow(Double($1) / 32768, 2) }
                batches.withLock { $0.append((power, samples.count)) }
            },
            progressed: { _, _ in },
            ended: { _, _ in end.finish() },
            failed: { end.finish(throwing: $0) }))
    defer { audio.close() }

    func take() -> [(power: Double, count: Int)] {
        batches.withLock { batches in
            defer { batches = [] }
            return batches
        }
    }
    func loudness(_ batches: [(power: Double, count: Int)]) -> Double {
        let count = batches.reduce(0) { $0 + $1.count }
        let power = batches.reduce(0) { $0 + $1.power } / Double(max(count, 1))
        return 10 * log10(max(power, 1e-12))
    }

    // Echo cancellation needs a moment to settle.
    try await Task.sleep(for: .seconds(1))
    _ = take()
    try await Task.sleep(for: .seconds(1))
    let room = take()

    let id = PlaybackId(responseId: "check", generation: 0)
    audio.play(id, recording)
    audio.finish(id)
    let length = Double(recording.data.count / 2) / Double(recording.sampleRate)
    let timeout = Task {
        try await Task.sleep(for: .seconds(length + 5))
        end.finish(throwing: CheckError.playbackNeverEnded)
    }
    defer { timeout.cancel() }
    for try await _ in ended {}
    let playing = take()
    let frames = playing.reduce(0) { $0 + $1.count }
    return Heard(
        room: loudness(room), playing: loudness(playing),
        batch: Double(frames) / 24 / Double(max(playing.count, 1)), underruns: audio.underruns)
}
