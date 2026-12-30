import Foundation

extension AudioBatch {
    public init(samples: [Int16], sampleRate: UInt32) {
        let data = samples.map(\.littleEndian).withUnsafeBytes { Data($0) }
        self.init(data: data, sampleRate: sampleRate)
    }

    public var samples: [Int16] {
        var samples = [Int16](repeating: 0, count: data.count / 2)
        _ = samples.withUnsafeMutableBytes { data.copyBytes(to: $0) }
        return samples.map(Int16.init(littleEndian:))
    }
}
