import SwiftUI

#if os(iOS)
    import UIKit
#endif

/// The whole app: choosing whom to call, then the call.
public struct RootView: View {
    let model: CallModel
    #if os(iOS)
        @Environment(\.scenePhase) private var scenePhase
    #endif

    public init(model: CallModel) {
        self.model = model
    }

    public var body: some View {
        Group {
            if model.phase == .idle {
                SetupView(model: model)
            } else {
                CallView(model: model)
            }
        }
        #if os(macOS)
            .frame(minWidth: 380, minHeight: 460)
        #else
            .onChange(of: scenePhase) {
                if scenePhase == .background { leave() }
            }
            .onChange(of: model.isInCall) {
                // A conversation can go on for long without a touch.
                UIApplication.shared.isIdleTimerDisabled = model.isInCall
            }
        #endif
    }
}

#if os(iOS)
    extension RootView {
        /// Hangs up, so that no call goes on unseen, and asks for the time it
        /// takes to tell the server.
        private func leave() {
            guard model.isInCall else { return }
            let app = UIApplication.shared
            let task = app.beginBackgroundTask()
            model.hangUp(because: "The call ended because you left the app.")
            Task {
                let deadline = ContinuousClock.now + .seconds(5)
                while model.isInCall, ContinuousClock.now < deadline {
                    try? await Task.sleep(for: .milliseconds(50))
                }
                app.endBackgroundTask(task)
            }
        }
    }
#endif

/// One sentence about something that needs attention.
struct NoticeView: View {
    let text: String
    let dismiss: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Label(text, systemImage: "exclamationmark.triangle.fill")
                .symbolRenderingMode(.multicolor)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
            Spacer(minLength: 8)
            Button("Dismiss", systemImage: "xmark", action: dismiss)
                .labelStyle(.iconOnly)
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
        }
        .font(.callout)
        .padding(10)
        .background(.quaternary.opacity(0.6), in: .rect(cornerRadius: 8))
    }
}
