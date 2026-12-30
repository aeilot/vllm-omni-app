import AVFAudio
import OmniCore
import os

public enum AudioError: Error, Equatable {
    case microphoneDenied
    case noMicrophone
    /// The audio device keeps changing, so the engine cannot stay on.
    case unstableDevice
}

/// The microphone and the speaker during a conversation.
///
/// They share one engine, so that echo cancellation knows what the speaker plays
/// and can take it out of what the microphone hears.
public final class VoiceAudio: @unchecked Sendable {
    /// Called on a private queue, except that `stop` reports nothing itself.
    public struct Handlers: Sendable {
        /// About every 20 ms, at the rate passed to `start`.
        public var captured: @Sendable (AudioBatch) -> Void
        public var progressed: @Sendable (PlaybackId, Rendered) -> Void
        public var ended: @Sendable (PlaybackId, Rendered) -> Void
        /// The audio device went away and could not be replaced.
        public var failed: @Sendable (any Error) -> Void

        public init(
            captured: @escaping @Sendable (AudioBatch) -> Void,
            progressed: @escaping @Sendable (PlaybackId, Rendered) -> Void,
            ended: @escaping @Sendable (PlaybackId, Rendered) -> Void,
            failed: @escaping @Sendable (any Error) -> Void
        ) {
            self.captured = captured
            self.progressed = progressed
            self.ended = ended
            self.failed = failed
        }
    }

    enum Device {
        case hardware(echoCancellation: Bool)
        /// Renders on demand and hears what a test writes to `microphone`.
        case offline
    }

    private static let playbackRate: UInt32 = 24_000
    private static let interval = 0.02

    private let device: Device
    private let speaker = PlaybackQueue(sampleRate: playbackRate, cushion: Int(playbackRate) / 10)
    /// Only used by whoever calls `play`.
    private var playbackResampler: Resampler?

    private let level = OSAllocatedUnfairLock<Float>(initialState: 0)

    // Everything below belongs to this queue. All instances share it, so that one
    // has let go of the devices before the next takes them.
    private static let queue = DispatchQueue(label: "voice-audio", qos: .userInteractive)
    private var queue: DispatchQueue { Self.queue }
    private var engine: AVAudioEngine?
    private var sink: AVAudioSinkNode?
    private var started = ContinuousClock.now
    private var restarts: [ContinuousClock.Instant] = []
    private(set) var microphone = MicrophoneBuffer(capacity: 1)
    private var captureResampler: Resampler?
    private var captureRate: UInt32 = 0
    private var latency: Double?
    private var handlers: Handlers?
    private var pump: (any DispatchSourceTimer)?
    private var observers: [any NSObjectProtocol] = []

    /// Without echo cancellation, the model hears itself through the speaker.
    public convenience init(echoCancellation: Bool = true) {
        self.init(device: .hardware(echoCancellation: echoCancellation))
    }

    init(device: Device) {
        self.device = device
    }

    deinit {
        pump?.cancel()
        observers.forEach(NotificationCenter.default.removeObserver)
    }

    /// How often a reply ran dry before all of it had arrived.
    public var underruns: Int { speaker.underruns }

    /// Seconds of a reply that are collected before it starts to play.
    public var cushion: Double { Double(speaker.cushion) / Double(speaker.sampleRate) }

    /// How loud the microphone is right now, from 0 to 1. Independent of whether
    /// the model speaks or the conversation is muted.
    public var microphoneLevel: Float { level.withLock { $0 } }

    /// Whether a reply is coming out of the speaker.
    public var isPlaying: Bool { speaker.isPlaying }

    /// Asks for the microphone if necessary, then turns it on. Returns once it
    /// can hear the user.
    public func start(captureRate: UInt32, handlers: Handlers) async throws {
        if case .hardware = device, await !AVAudioApplication.requestRecordPermission() {
            throw AudioError.microphoneDenied
        }
        try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, any Error>) in
            queue.async {
                done.resume(with: Result { try self.open(captureRate: captureRate, handlers) })
            }
        }
        if case .hardware = device { try await settle() }
    }

    /// Echo cancellation reconfigures the devices right after it starts. That
    /// stops the engine for about a second, in which nothing is heard.
    private func settle() async throws {
        let deadline = ContinuousClock.now + .seconds(4)
        while ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(50))
            let settled = await withCheckedContinuation { done in
                queue.async { [self] in
                    let running = engine?.isRunning ?? false
                    let age = ContinuousClock.now - started
                    done.resume(returning: running && age > .milliseconds(200))
                }
            }
            if settled { return }
        }
    }

    /// Turns the microphone off and drops any audio left to play.
    public func close() {
        queue.async { [self] in
            pump?.cancel()
            pump = nil
            observers.forEach(NotificationCenter.default.removeObserver)
            observers = []
            handlers = nil
            if case .hardware = device, engine?.isRunning == true {
                latency = outputDeviceLatency()
            }
            engine?.stop()
            engine = nil
            sink = nil
            level.withLock { $0 = 0 }
            #if os(iOS)
                if case .hardware = device {
                    try? AVAudioSession.sharedInstance().setActive(
                        false, options: .notifyOthersOnDeactivation)
                }
            #endif
        }
    }

    /// Seconds between handing audio to the device and hearing it, as the system
    /// estimated it when the audio closed. Nil if it is not known. Waits for a
    /// close that is under way.
    public func outputLatency() async -> Double? {
        await withCheckedContinuation { done in
            queue.async { [self] in done.resume(returning: latency) }
        }
    }

    // MARK: Playback. Call these from one place, in the order of the events.

    public func play(_ id: PlaybackId, _ audio: AudioBatch) {
        var samples = audio.samples.map(Float.init(pcm:))
        if audio.sampleRate != Self.playbackRate {
            if playbackResampler?.from != Double(audio.sampleRate) {
                playbackResampler = Resampler(
                    from: Double(audio.sampleRate), to: Double(Self.playbackRate))
            }
            samples = playbackResampler?.convert(samples) ?? []
        }
        speaker.play(id, samples)
    }

    /// All of the reply was passed to `play`. `ended` is called once it was heard.
    public func finish(_ id: PlaybackId) {
        speaker.finish(id)
    }

    /// Goes silent at once. Returns what was heard, or nil if the reply has
    /// already ended.
    public func stop(_ id: PlaybackId) -> Rendered? {
        speaker.stop(id)
    }

    // MARK: Engine

    private func open(captureRate: UInt32, _ handlers: Handlers) throws {
        self.captureRate = captureRate
        #if os(iOS)
            if case .hardware = device {
                let session = AVAudioSession.sharedInstance()
                try session.setCategory(.playAndRecord, mode: .voiceChat, options: .defaultToSpeaker)
                try session.setPreferredIOBufferDuration(Self.interval / 2)
                try session.setActive(true)
            }
        #endif
        let engine = try makeEngine()
        self.engine = engine
        self.handlers = handlers
        // Starting can already change the devices, which stops the engine again.
        observe()
        engine.prepare()
        try engine.start()
        started = .now

        let pump = DispatchSource.makeTimerSource(flags: .strict, queue: queue)
        pump.schedule(deadline: .now(), repeating: Self.interval, leeway: .milliseconds(2))
        pump.setEventHandler { [weak self] in self?.exchange() }
        pump.activate()
        self.pump = pump
    }

    /// Connects everything without turning the microphone on.
    func makeEngine() throws -> AVAudioEngine {
        let engine = AVAudioEngine()
        switch device {
        case .offline:
            let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1)!
            try engine.enableManualRenderingMode(.offline, format: format, maximumFrameCount: 4096)
            useMicrophone(sampleRate: format.sampleRate)
        case .hardware(let echoCancellation):
            // Changes the formats of both ends, so it comes first.
            if echoCancellation {
                let input = engine.inputNode
                try input.setVoiceProcessingEnabled(true)
                input.voiceProcessingOtherAudioDuckingConfiguration = .init(
                    enableAdvancedDucking: false, duckingLevel: .min)
            }
            try connectDevices(to: engine)
        }

        let format = AVAudioFormat(
            standardFormatWithSampleRate: Double(speaker.sampleRate), channels: 1)!
        let source = Self.source(of: speaker, format: format)
        engine.attach(source)
        engine.connect(source, to: engine.mainMixerNode, format: format)
        return engine
    }

    /// Connects the microphone and the speaker in the formats they have now.
    private func connectDevices(to engine: AVAudioEngine) throws {
        if let sink { engine.detach(sink) }
        let format = engine.inputNode.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else {
            throw AudioError.noMicrophone
        }
        useMicrophone(sampleRate: format.sampleRate)
        let sink = Self.receiver(for: microphone)
        engine.attach(sink)
        engine.connect(engine.inputNode, to: sink, format: format)
        self.sink = sink
        // Echo cancellation needs one sample rate at both ends. Left alone, the
        // engine may pick another for the speaker and fail to start.
        engine.connect(
            engine.mainMixerNode, to: engine.outputNode,
            format: AVAudioFormat(standardFormatWithSampleRate: format.sampleRate, channels: 1))
    }

    private func useMicrophone(sampleRate: Double) {
        microphone = MicrophoneBuffer(capacity: Int(sampleRate))
        captureResampler = Resampler(from: sampleRate, to: Double(captureRate))
    }

    // These blocks run on realtime threads, so they capture nothing but a buffer.

    private static func receiver(for microphone: MicrophoneBuffer) -> AVAudioSinkNode {
        AVAudioSinkNode { _, frames, buffers in
            // Any further channels are processing by-products.
            if let data = buffers.pointee.mBuffers.mData {
                let samples = data.assumingMemoryBound(to: Float.self)
                microphone.write(UnsafeBufferPointer(start: samples, count: Int(frames)))
            }
            return noErr
        }
    }

    private static func source(of speaker: PlaybackQueue, format: AVAudioFormat)
        -> AVAudioSourceNode
    {
        AVAudioSourceNode(format: format) { _, _, frames, buffers in
            if let data = buffers.pointee.mBuffers.mData {
                let samples = data.assumingMemoryBound(to: Float.self)
                speaker.render(into: UnsafeMutableBufferPointer(start: samples, count: Int(frames)))
            }
            return noErr
        }
    }

    /// Moves audio and reports between the realtime threads and the handlers.
    private func exchange() {
        guard let handlers else { return }
        let captured = captureResampler?.convert(microphone.read()) ?? []
        if !captured.isEmpty {
            let power = captured.reduce(0) { $0 + $1 * $1 } / Float(captured.count)
            level.withLock { $0 = min(power.squareRoot(), 1) }
            handlers.captured(
                AudioBatch(samples: captured.map(Int16.init(clamping:)), sampleRate: captureRate))
        }
        switch speaker.report() {
        case .progress(let id, let rendered): handlers.progressed(id, rendered)
        case .ended(let id, let rendered): handlers.ended(id, rendered)
        case nil: break
        }
    }

    // MARK: Device changes

    private func observe() {
        let center = NotificationCenter.default
        observers.append(
            center.addObserver(forName: .AVAudioEngineConfigurationChange, object: nil, queue: nil) {
                [weak self] _ in self?.recover()
            })
        #if os(iOS)
            observers.append(
                center.addObserver(
                    forName: AVAudioSession.interruptionNotification, object: nil, queue: nil
                ) { [weak self] notification in
                    // The session comes back once a phone call or an alarm is over.
                    let type = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
                    if type == AVAudioSession.InterruptionType.ended.rawValue {
                        try? AVAudioSession.sharedInstance().setActive(true)
                        self?.recover()
                    }
                })
        #endif
    }

    /// Goes on with the current devices. A reply resumes where it was.
    ///
    /// Keeps the engine, because letting go of one changes the devices again and
    /// would stop its replacement.
    private func recover() {
        queue.async { [self] in
            // The engine stops itself when its device changes.
            guard let handlers, let engine, !engine.isRunning else { return }
            do {
                let now = ContinuousClock.now
                restarts = restarts.filter { now - $0 < .seconds(10) } + [now]
                guard restarts.count <= 8 else { throw AudioError.unstableDevice }
                try connectDevices(to: engine)
                engine.prepare()
                try engine.start()
                started = .now
            } catch {
                self.handlers = nil
                handlers.failed(error)
            }
        }
    }

    // MARK: Testing

    /// What the speaker would play next, at 48 kHz.
    func renderOffline(_ frames: AVAudioFrameCount) throws -> [Float] {
        try queue.sync {
            guard let engine,
                let buffer = AVAudioPCMBuffer(
                    pcmFormat: engine.manualRenderingFormat, frameCapacity: frames)
            else { return [] }
            _ = try engine.renderOffline(frames, to: buffer)
            return Array(
                UnsafeBufferPointer(
                    start: buffer.floatChannelData![0], count: Int(buffer.frameLength)))
        }
    }

    /// Stands in for someone speaking, at 48 kHz.
    func hearOffline(_ samples: [Float]) {
        queue.sync { samples.withUnsafeBufferPointer { microphone.write($0) } }
    }
}
