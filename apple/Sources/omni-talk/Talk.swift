import Foundation
import OmniAudio
import OmniCore

private let limit = Duration.seconds(180)

/// Reads the key without showing it. Returns nil outside a terminal.
private func askForKey() -> String? {
    var buffer = [CChar](repeating: 0, count: 1024)
    defer { buffer.withUnsafeMutableBytes { _ = memset_s($0.baseAddress, $0.count, 0, $0.count) } }
    let prompt = "Paste your Fish Audio API key and press Return (it stays hidden): "
    guard let key = readpassphrase(prompt, &buffer, buffer.count, RPP_REQUIRE_TTY) else { return nil }
    return String(cString: key).trimmingCharacters(in: .whitespaces)
}

/// Holds a conversation with Fish Audio in the terminal.
func talk() async throws {
    guard let key = ProcessInfo.processInfo.environment["FISH_API_KEY"] ?? askForKey(),
        !key.isEmpty
    else { Main.fail("There is no API key.\n\n\(usage)") }
    let conversation = try Conversation.connect(
        backend: .fishRealtime, options: Options(), apiKey: key)
    print("Calling \(conversation.address()).")

    let typing = Task {
        for try await line in FileHandle.standardInput.bytes.lines {
            let line = line.trimmingCharacters(in: .whitespaces)
            guard line.hasPrefix("/") else {
                if !line.isEmpty { conversation.sendText(text: line, wantsAnswer: true) }
                continue
            }
            // What the model says can appear in the middle of a command, and then
            // people start over. Never send a botched one as text.
            switch line.split(separator: "/").last {
            case "mute": conversation.setMuted(muted: true)
            case "unmute": conversation.setMuted(muted: false)
            case "stop": conversation.stopReply()
            case "quit": conversation.close()
            default: print("  (no such command: \(line))")
            }
        }
    }
    let timer = Task {
        try await Task.sleep(for: limit)
        print("Hanging up after \(limit).")
        conversation.close()
    }
    // Control-C hangs up properly, so the summary still appears.
    signal(SIGINT, SIG_IGN)
    let interrupt = DispatchSource.makeSignalSource(signal: SIGINT)
    interrupt.setEventHandler { conversation.close() }
    interrupt.activate()
    defer {
        interrupt.cancel()
        typing.cancel()
        timer.cancel()
    }

    let call = Call(conversation)
    var words: [String: String] = [:]
    try await call.run { event in
        switch event {
        case .ready:
            print("Connected. The microphone is on. You can speak now. Type /quit to hang up.")
        case .replyText(let id, let text):
            words[id, default: ""] += text
        case .replyCompleted(let id):
            print("< \(words.removeValue(forKey: id) ?? "")")
        case .replyInterrupted(let id):
            // The words run ahead of the voice, so some of these went unheard.
            print("< [interrupted] \(words.removeValue(forKey: id) ?? "")")
        case .textAccepted:
            print("  (text accepted)")
        case .textRejected(let reason):
            print("  (text refused: \(reason))")
        case .serverProblem(let error):
            print("  (server problem: \(error.message))")
        case .irregularity(let anomaly):
            print("  (irregularity: \(anomaly))")
        case .ended(let end):
            print("Ended: \(end). Playback ran dry \(call.audio.underruns) times.")
        case .play, .finish, .stop, .decode:
            break
        }
    }
}
