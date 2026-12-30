import OmniUI
import SwiftUI

@main
struct VLLMOmniApp: App {
    #if os(macOS)
        @NSApplicationDelegateAdaptor private var delegate: AppDelegate
    #endif
    @State private var model = CallModel()

    var body: some Scene {
        // One window, because there is one microphone.
        #if os(macOS)
            Window("vLLM-Omni", id: "call") {
                RootView(model: model)
            }
            .defaultSize(width: 460, height: 620)
        #else
            WindowGroup {
                RootView(model: model)
            }
        #endif
    }
}

#if os(macOS)
    /// Closing the window quits, so that no call goes on unseen.
    private final class AppDelegate: NSObject, NSApplicationDelegate {
        func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
            true
        }
    }
#endif
