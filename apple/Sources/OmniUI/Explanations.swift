import OmniAudio
import OmniCore

#if os(macOS)
    private let settings = "System Settings"
#else
    private let settings = "Settings"
#endif

/// Says in a sentence what went wrong and, where possible, what to do.
func explain(_ error: any Error) -> String {
    switch error {
    case StartError.InvalidAddress:
        "That is not a server address. It should look like wss://example.com."
    case StartError.InsecureAddress:
        "This address is not encrypted. Use wss://, or ws:// for a server on this device."
    case StartError.AddressContainsCredentials:
        "Leave the user name and password out of the address."
    case StartError.InvalidApiKey:
        "The API key is empty or has characters that cannot be sent."
    case StartError.OutOfResources:
        "The call could not start. Quit a few apps and try again."
    case AudioError.microphoneDenied:
        "The microphone is not allowed. Turn it on in \(settings), under Privacy & Security."
    case AudioError.noMicrophone:
        "There is no microphone. Connect one and call again."
    case AudioError.unstableDevice:
        "The audio device keeps changing. Choose another one and call again."
    default:
        "The microphone or the speaker could not be used. \(error.localizedDescription)"
    }
}

/// Returns nil if the user ended the call, which needs no explanation.
func explain(_ end: SessionEnd) -> String? {
    switch end {
    case .closedByUser: nil
    case .closedByServer(let reason?): "The server ended the call: \(reason)"
    case .closedByServer(nil): "The server ended the call."
    case .failed(let error): "The server ended the call: \(error.message)"
    case .disconnected(.unreachable(let detail)) where detail.contains("HTTP error: 401"):
        "The server did not accept the API key."
    case .disconnected(.unreachable(let detail)) where detail.contains("HTTP error: 402"):
        "The account has no credit left, or the key reached its spending limit."
    case .disconnected(.unreachable(let detail)) where detail.contains("HTTP error: 403"):
        "This API key may not be used for realtime calls."
    case .disconnected(.unreachable(let detail)): "The server could not be reached. \(detail)"
    case .disconnected(.handshakeTimedOut): "The server did not answer in time."
    case .disconnected(.lost): "The connection was lost."
    case .disconnected(.backlogged): "The connection is too slow for a call."
    case .disconnected(.invalidEvent): "The server sent something this app does not understand."
    }
}

func explain(_ reason: TextUnavailable) -> String {
    switch reason {
    case .notReady: "Text can be sent once the call has started."
    case .unverified: "Typing has not been verified with this model, so it is turned off."
    case .notAdvertised: "This server does not take typed text."
    case .manualResponses: "This server takes typed text only when it answers automatically."
    }
}
