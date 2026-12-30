import OmniCore

/// Holds one queue at a time, as a native player would. Audio is rendered only
/// when the test says so.
struct SimulatedPlayer {
    private(set) var active: PlaybackId?
    private var queue: [Int16] = []
    private var rendered: UInt64 = 0
    private let sampleRate: UInt32 = 24_000

    mutating func play(_ id: PlaybackId, _ audio: AudioBatch) {
        precondition(active == nil || active == id, "played over a live queue")
        active = id
        queue += audio.samples
    }

    /// Returns what reached the speaker.
    mutating func render(_ frames: Int) -> [Int16] {
        let heard = Array(queue.prefix(frames))
        queue.removeFirst(heard.count)
        rendered += UInt64(heard.count)
        return heard
    }

    /// Drops the queue and returns the final count. Dropped frames are left out.
    mutating func end(_ id: PlaybackId) -> Rendered? {
        guard active == id else { return nil }
        defer { (active, queue, rendered) = (nil, [], 0) }
        return Rendered(frames: rendered, sampleRate: sampleRate)
    }
}
