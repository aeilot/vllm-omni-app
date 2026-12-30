import SwiftUI

/// The whole app: choosing whom to call, then the call.
public struct RootView: View {
    let model: CallModel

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
        #endif
    }
}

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
