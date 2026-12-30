import AVFAudio

/// Converts one continuous mono stream to another sample rate.
final class Resampler {
    let from: Double
    private let to: Double
    private let converter: AVAudioConverter

    init?(from: Double, to: Double) {
        guard let input = AVAudioFormat(standardFormatWithSampleRate: from, channels: 1),
            let output = AVAudioFormat(standardFormatWithSampleRate: to, channels: 1),
            let converter = AVAudioConverter(from: input, to: output)
        else { return nil }
        // Otherwise it waits for audio that has not been captured yet.
        converter.primeMethod = .none
        (self.from, self.to, self.converter) = (from, to, converter)
    }

    /// Joins calls without a seam. Delays the stream by less than a millisecond.
    func convert(_ samples: [Float]) -> [Float] {
        guard from != to else { return samples }
        // The converter takes 4096 frames at a time and drops the rest of a
        // larger buffer. One arrives whenever the reader was held up.
        return stride(from: 0, to: samples.count, by: 1024).flatMap {
            convertPiece(samples[$0..<min($0 + 1024, samples.count)])
        }
    }

    private func convertPiece(_ samples: ArraySlice<Float>) -> [Float] {
        let room = AVAudioFrameCount(Double(samples.count) * to / from) + 64
        guard
            let input = AVAudioPCMBuffer(
                pcmFormat: converter.inputFormat, frameCapacity: AVAudioFrameCount(samples.count)),
            let output = AVAudioPCMBuffer(pcmFormat: converter.outputFormat, frameCapacity: room)
        else { return [] }
        input.frameLength = input.frameCapacity
        samples.withUnsafeBufferPointer {
            input.floatChannelData![0].update(from: $0.baseAddress!, count: $0.count)
        }

        nonisolated(unsafe) var next: AVAudioPCMBuffer? = input
        converter.convert(to: output, error: nil) { _, status in
            defer { next = nil }
            status.pointee = next == nil ? .noDataNow : .haveData
            return next
        }
        return Array(
            UnsafeBufferPointer(start: output.floatChannelData![0], count: Int(output.frameLength)))
    }
}

extension Float {
    init(pcm: Int16) { self = Float(pcm) / 32768 }
}

extension Int16 {
    init(clamping sample: Float) {
        self = Int16((sample * 32768).rounded().clamped(to: -32768...32767))
    }
}

extension Float {
    fileprivate func clamped(to range: ClosedRange<Float>) -> Float {
        // A NaN would trap when converted to an integer.
        isNaN ? 0 : Swift.min(Swift.max(self, range.lowerBound), range.upperBound)
    }
}
