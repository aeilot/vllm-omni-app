import os

/// Carries captured audio off the microphone's realtime thread.
final class MicrophoneBuffer: Sendable {
    private struct State {
        var samples: [Float]
        var start = 0
        var count = 0
    }

    private let state: OSAllocatedUnfairLock<State>

    init(capacity: Int) {
        state = OSAllocatedUnfairLock(
            initialState: State(samples: Array(repeating: 0, count: capacity)))
    }

    /// Called from the realtime thread, which must not allocate. Audio that does
    /// not fit is lost, which takes a reader that has been stuck for a while.
    func write(_ input: UnsafeBufferPointer<Float>) {
        state.withLockUnchecked { state in
            let capacity = state.samples.count
            for sample in input.prefix(capacity - state.count) {
                state.samples[(state.start + state.count) % capacity] = sample
                state.count += 1
            }
        }
    }

    func read() -> [Float] {
        state.withLock { state in
            let capacity = state.samples.count
            let samples = (0..<state.count).map { state.samples[(state.start + $0) % capacity] }
            state.start = (state.start + state.count) % capacity
            state.count = 0
            return samples
        }
    }
}
