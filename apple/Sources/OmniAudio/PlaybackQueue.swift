import OmniCore
import os

/// The audio of one reply on its way to the speaker.
///
/// The speaker's realtime thread takes samples while other threads add or drop
/// them. The lock is only ever held for a short copy.
final class PlaybackQueue: Sendable {
    enum Report: Equatable {
        case progress(PlaybackId, Rendered)
        case ended(PlaybackId, Rendered)
    }

    private struct State {
        var id: PlaybackId?
        var chunks: [[Float]] = []
        /// The chunk being played, and how much of it has been.
        var chunk = 0
        var offset = 0
        var queued = 0
        var rendered: UInt64 = 0
        var reported: UInt64 = 0
        var finishing = false
        var flowing = false
        var starved = false
        var underruns = 0
    }

    let sampleRate: UInt32
    private let cushion: Int
    private let state = OSAllocatedUnfairLock(initialState: State())

    /// Holds a reply back until `cushion` frames are there, or all of it is. The
    /// same goes for a reply that ran dry, since one pause beats many clicks.
    init(sampleRate: UInt32, cushion: Int) {
        self.sampleRate = sampleRate
        self.cushion = cushion
    }

    var underruns: Int { state.withLock { $0.underruns } }
    var isPlaying: Bool { state.withLock { $0.flowing && $0.queued > 0 } }

    func play(_ id: PlaybackId, _ samples: [Float]) {
        guard !samples.isEmpty else { return }
        state.withLock { state in
            assert(state.id == nil || state.id == id, "played over a live queue")
            state.id = id
            state.chunks.append(samples)
            state.queued += samples.count
            // Running dry only matters if there was more to come.
            if state.starved {
                state.underruns += 1
                state.starved = false
            }
            state.flowing = state.flowing || state.queued >= cushion
        }
    }

    /// No more audio will follow, so whatever is left can play.
    func finish(_ id: PlaybackId) {
        state.withLock { state in
            guard state.id == id else { return }
            state.finishing = true
            state.flowing = true
        }
    }

    /// Drops what has not been played and returns how much was.
    func stop(_ id: PlaybackId) -> Rendered? {
        state.withLock { $0.id == id ? end(&$0) : nil }
    }

    /// Fills `output` from the realtime thread, which must not allocate or free.
    func render(into output: UnsafeMutableBufferPointer<Float>) {
        output.update(repeating: 0)
        state.withLockUnchecked { state in
            guard state.flowing else { return }
            var filled = 0
            while filled < output.count, state.chunk < state.chunks.count {
                let taken = state.chunks[state.chunk].withUnsafeBufferPointer { chunk in
                    let count = min(output.count - filled, chunk.count - state.offset)
                    let source = UnsafeBufferPointer(
                        rebasing: chunk[state.offset..<state.offset + count])
                    _ = UnsafeMutableBufferPointer(rebasing: output[filled...]).update(from: source)
                    return (count: count, isLast: state.offset + count == chunk.count)
                }
                filled += taken.count
                state.offset += taken.count
                if taken.isLast {
                    state.chunk += 1
                    state.offset = 0
                }
            }
            state.queued -= filled
            state.rendered += UInt64(filled)
            if state.queued == 0, !state.finishing {
                state.flowing = false
                state.starved = true
            }
        }
    }

    /// What changed since the last call. Also frees the audio that was played.
    func report() -> Report? {
        state.withLock { state in
            guard let id = state.id else { return nil }
            if state.finishing, state.queued == 0 {
                return .ended(id, end(&state))
            }
            state.chunks.removeFirst(state.chunk)
            state.chunk = 0
            guard state.rendered > state.reported else { return nil }
            state.reported = state.rendered
            return .progress(id, Rendered(frames: state.rendered, sampleRate: sampleRate))
        }
    }

    private func end(_ state: inout State) -> Rendered {
        let rendered = Rendered(frames: state.rendered, sampleRate: sampleRate)
        state = State(underruns: state.underruns)
        return rendered
    }
}
