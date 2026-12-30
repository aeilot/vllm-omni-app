import OmniUI
import SwiftUI

@main
struct VLLMOmniApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate
    @State private var model = CallModel()

    var body: some Scene {
        // One window, because there is one microphone.
        Window("vLLM-Omni", id: "call") {
            RootView(model: model)
        }
        .defaultSize(width: 460, height: 620)
    }
}

/// Closing the window quits, so that no call goes on unseen.
private final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}
