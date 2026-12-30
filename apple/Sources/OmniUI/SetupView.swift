import OmniCore
import SwiftUI

/// The backends to choose from. The raw values are kept in the settings.
enum BackendChoice: String, CaseIterable, Identifiable {
    case fish, qwen, miniCpm

    var id: Self { self }

    var name: String {
        switch self {
        case .fish: "Fish Audio Realtime1-Mini"
        case .qwen: "Qwen3-Omni"
        case .miniCpm: "MiniCPM-o 4.5"
        }
    }

    var isHosted: Bool { self == .fish }

    func backend(address: String) -> Backend {
        switch self {
        case .fish: .fishRealtime
        case .qwen: .qwen3Vad(address: address)
        case .miniCpm: .miniCpmNative(address: address)
        }
    }
}

extension Backend {
    var name: String {
        switch self {
        case .fishRealtime: BackendChoice.fish.name
        case .qwen3Vad: BackendChoice.qwen.name
        case .miniCpmNative: BackendChoice.miniCpm.name
        }
    }

    /// Where the user's voice goes.
    var server: String {
        switch self {
        case .fishRealtime: "api.fish.audio"
        case .qwen3Vad(let address), .miniCpmNative(let address): address
        }
    }
}

struct SetupView: View {
    let model: CallModel
    var keys = KeyStore()

    @AppStorage("backend") private var choice = BackendChoice.fish
    #if os(macOS)
        @AppStorage("serverAddress") private var address = "ws://localhost:8099"
    #else
        @AppStorage("serverAddress") private var address = ""
    #endif
    @State private var newKey = ""
    @State private var hasKey = false

    private var backend: Backend {
        choice.backend(address: address.trimmingCharacters(in: .whitespaces))
    }

    private var canStart: Bool {
        choice.isHosted ? hasKey || !newKey.isEmpty : !address.isEmpty
    }

    var body: some View {
        Form {
            Section {
                Picker("Model", selection: $choice) {
                    ForEach(BackendChoice.allCases) { Text($0.name).tag($0) }
                }
                if choice.isHosted {
                    keyField
                } else {
                    TextField("Server", text: $address, prompt: Text("wss://example.com"))
                        .autocorrectionDisabled()
                        #if os(iOS)
                            .textInputAutocapitalization(.never)
                            .keyboardType(.URL)
                        #endif
                }
            } footer: {
                Text(footer)
                    .font(.callout)
                    // A footer is already dimmed on iOS, and this must be read.
                    .foregroundStyle(Color.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .formStyle(.grouped)
        .safeAreaInset(edge: .top) {
            if let notice = model.notice {
                NoticeView(text: notice) { model.notice = nil }
                    .padding([.horizontal, .top], 20)
            }
        }
        .safeAreaInset(edge: .bottom) {
            Button(action: start) {
                Label("Start Call", systemImage: "phone.fill")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .keyboardShortcut(.defaultAction)
            .disabled(!canStart)
            .padding(20)
        }
        .onChange(of: choice, initial: true) {
            newKey = ""
            hasKey = keys.hasKey(for: backend.server)
        }
    }

    @ViewBuilder private var keyField: some View {
        if hasKey {
            LabeledContent("API key") {
                HStack {
                    Text("Saved in your keychain").foregroundStyle(.secondary)
                    Button("Remove", action: removeKey)
                }
            }
        } else {
            SecureField("API key", text: $newKey, prompt: Text("Paste your API key"))
        }
    }

    private var footer: String {
        switch choice {
        case .fish:
            """
            What your microphone hears goes to \(backend.server). Fish Audio charges about $1.20 \
            per hour until you hang up, silence included.
            """
        case .qwen, .miniCpm:
            """
            What your microphone hears goes to this vLLM-Omni server. This model has not been \
            tried with a live server yet.
            """
        }
    }

    private func start() {
        do {
            guard choice.isHosted else {
                model.start(backend, apiKey: nil)
                return
            }
            let typed = newKey.trimmingCharacters(in: .whitespacesAndNewlines)
            if !typed.isEmpty {
                try keys.save(typed, for: backend.server)
                newKey = ""
                hasKey = true
            }
            guard let key = try keys.key(for: backend.server) else {
                hasKey = false
                return
            }
            model.start(backend, apiKey: key)
        } catch {
            model.notice = "The keychain could not be used. \(error.localizedDescription)"
        }
    }

    private func removeKey() {
        do {
            try keys.remove(for: backend.server)
            hasKey = false
        } catch {
            model.notice = "The key could not be removed. \(error.localizedDescription)"
        }
    }
}

#Preview("Setup") {
    SetupView(model: .sample(.idle)).frame(width: 420, height: 520)
}
