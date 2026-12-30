import Foundation
import OmniAudio
import OmniCore

let usage = """
    Usage: omni-talk
           omni-talk check <recording>

    Talks to Fish Audio Realtime1-Mini through the microphone and the speaker.
    This sends what the microphone hears to Fish Audio and costs about $1.20 per
    hour. It hangs up after 3 minutes. The API key is read from FISH_API_KEY,
    or asked for if that is not set. It is not saved.

    While talking, type a message and press Return to send it, or one of
      /mute  /unmute  /stop  /quit

    `check` needs no key and sends nothing. It plays the recording and measures
    how much of it the microphone picks up, with and without echo cancellation.
    """

@main
struct Main {
    static func main() async {
        setvbuf(stdout, nil, _IOLBF, 0)
        let arguments = Array(CommandLine.arguments.dropFirst())
        do {
            switch arguments.first {
            case nil: try await talk()
            case "check" where arguments.count == 2: try await check(recording: arguments[1])
            default: fail(usage)
            }
        } catch AudioError.microphoneDenied {
            fail("The microphone is not allowed. Allow it for this terminal in System Settings, under Privacy & Security.")
        } catch AudioError.noMicrophone {
            fail("There is no microphone.")
        } catch AudioError.unstableDevice {
            fail("The audio device keeps changing, so the microphone and the speaker cannot stay on.")
        } catch {
            fail("\(error)")
        }
    }

    static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data((message + "\n").utf8))
        exit(2)
    }
}
