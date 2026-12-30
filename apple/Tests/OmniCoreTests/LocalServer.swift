import Foundation
import Network

/// A WebSocket server on this device that plays the backend's part.
final class LocalServer: Sendable {
    typealias Message = [String: any Sendable]

    let address: String
    private let listener: NWListener
    private let connections: AsyncStream<NWConnection>
    private static let queue = DispatchQueue(label: "local-server")

    init() async throws {
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        parameters.defaultProtocolStack.applicationProtocols.insert(
            NWProtocolWebSocket.Options(), at: 0)
        let listener = try NWListener(using: parameters)
        let (connections, arrival) = AsyncStream.makeStream(of: NWConnection.self)
        listener.newConnectionHandler = { connection in
            connection.start(queue: Self.queue)
            arrival.yield(connection)
        }
        let states = AsyncStream<NWListener.State> { continuation in
            listener.stateUpdateHandler = { continuation.yield($0) }
        }
        listener.start(queue: Self.queue)
        for await state in states {
            if case .failed(let error) = state { throw error }
            if case .ready = state { break }
        }
        self.listener = listener
        self.connections = connections
        address = "ws://127.0.0.1:\(listener.port!.rawValue)"
    }

    deinit { listener.cancel() }

    func accept() async -> Peer {
        for await connection in connections { return Peer(connection: connection) }
        fatalError("the listener stopped")
    }

    struct Peer: Sendable {
        let connection: NWConnection

        func send(_ message: Message) async throws {
            let data = try JSONSerialization.data(withJSONObject: message)
            let context = NWConnection.ContentContext(
                identifier: "event", metadata: [NWProtocolWebSocket.Metadata(opcode: .text)])
            try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, Error>) in
                connection.send(
                    content: data, contentContext: context,
                    completion: .contentProcessed { error in
                        if let error { done.resume(throwing: error) } else { done.resume() }
                    })
            }
        }

        /// The next event from the client, or nil once it hangs up.
        func receive() async -> Received? {
            await withCheckedContinuation { done in
                connection.receiveMessage { data, context, _, _ in
                    let metadata =
                        context?.protocolMetadata(definition: NWProtocolWebSocket.definition)
                        as? NWProtocolWebSocket.Metadata
                    guard metadata?.opcode == .text, let data else {
                        done.resume(returning: nil)
                        return
                    }
                    done.resume(returning: Received(data: data))
                }
            }
        }

        /// Answers the opening of a session as vLLM-Omni does.
        func openSession(_ session: Message = [:]) async throws {
            let opening = await receive()
            guard opening?["type"] == "session.update" else { throw Unexpected() }
            try await send(["type": "session.updated", "session": session])
        }

        /// Waits until the client asks to close, then confirms it. Confirming any
        /// sooner would look as if the server had ended the session.
        func confirmClose() async {
            while let event = await receive(), event["type"] != "session.close" {}
            // The client waits a second for this and then hangs up regardless, so
            // on a slow machine it may already be gone.
            try? await send(["type": "session.closed"])
        }

        func sendAudio(_ responseID: String, _ audio: Data, format: String = "pcm16") async throws {
            try await send([
                "type": "response.output_audio.delta", "response_id": responseID,
                "delta": audio.base64EncodedString(), "format": format, "sample_rate_hz": 24_000,
            ])
        }
    }

    struct Unexpected: Error {}

    struct Received: Sendable {
        let data: Data

        private var fields: [String: Any] {
            (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
        }

        subscript(name: String) -> String? { fields[name] as? String }

        func number(_ name: String) -> Int? { fields[name] as? Int }
    }
}
