import Foundation
import OmniAudio
import OmniCore
import SwiftUI
import UniformTypeIdentifiers

/// When things happened in a call, for comparing devices and finding delays.
///
/// It has numbers and fixed names only. What was said, the API key and the
/// address of a server of the user's own stay out.
struct CallTrace: FileDocument, Equatable {
    static let readableContentTypes: [UTType] = [.json]

    let json: Data
    let fileName: String

    @MainActor
    init?(of call: Call, with backend: Backend, on date: Date = .now) async {
        // The core keeps content out of its events.
        guard let events = try? JSONSerialization.jsonObject(with: Data(call.conversation.trace().utf8))
        else { return nil }
        let audio = call.audio
        var player: [String: Any] = [
            "kind": "native", "buffer_ms": Self.milliseconds(audio.cushion),
            "ran_dry": audio.underruns,
        ]
        player["output_latency_ms"] = await audio.outputLatency().map(Self.milliseconds)
        let content: [String: Any] = [
            "backend": backend.traceName, "date": date.formatted(.iso8601),
            "device": Self.deviceModel, "os": Self.system, "player": player, "events": events,
        ]
        guard
            let json = try? JSONSerialization.data(
                withJSONObject: content, options: [.prettyPrinted, .sortedKeys])
        else { return nil }
        self.json = json
        // Several calls a day must not share a name, and a name cannot have colons.
        let time = date.formatted(.iso8601.timeSeparator(.omitted))
        fileName = "trace-\(time).json"
    }

    init(configuration: ReadConfiguration) throws {
        json = configuration.file.regularFileContents ?? Data()
        fileName = configuration.file.filename ?? "trace.json"
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: json)
    }

    private static func milliseconds(_ seconds: Double) -> Double {
        (seconds * 10_000).rounded() / 10
    }

    /// Such as `Mac16,12` or `iPhone15,4`. Shared by every device of that model.
    private static var deviceModel: String {
        #if targetEnvironment(simulator)
            "simulator"
        #else
            #if os(macOS)
                let name = "hw.model"
            #else
                let name = "hw.machine"
            #endif
            var size = 0
            guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0 else { return "unknown" }
            var value = [UInt8](repeating: 0, count: size)
            guard sysctlbyname(name, &value, &size, nil, 0) == 0 else { return "unknown" }
            return String(decoding: value.prefix { $0 != 0 }, as: UTF8.self)
        #endif
    }

    private static var system: String {
        let version = ProcessInfo.processInfo.operatingSystemVersion
        #if os(macOS)
            let name = "macOS"
        #else
            let name = "iOS"
        #endif
        return "\(name) \(version.majorVersion).\(version.minorVersion).\(version.patchVersion)"
    }
}

extension Backend {
    /// Leaves out the address, which may belong to the user.
    fileprivate var traceName: String {
        switch self {
        case .fishRealtime: "\(name), hosted API"
        case .qwen3Vad, .miniCpmNative: "\(name), vLLM-Omni"
        }
    }
}
