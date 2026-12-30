import AVFAudio

#if os(macOS)
    import CoreAudio
#endif

/// Seconds between handing audio to the current speaker and hearing it, as its
/// driver estimates it. Includes one buffer. Nil if the system does not say.
///
/// `AVAudioEngine` has a property for this, but it reads zero while echo
/// cancellation is on.
func outputDeviceLatency() -> Double? {
    #if os(macOS)
        let system = AudioObjectID(kAudioObjectSystemObject)
        guard
            let device: AudioObjectID = property(kAudioHardwarePropertyDefaultOutputDevice, of: system),
            let rate: Double = property(kAudioDevicePropertyNominalSampleRate, of: device), rate > 0
        else { return nil }
        let parts = [
            kAudioDevicePropertyLatency, kAudioDevicePropertySafetyOffset,
            kAudioDevicePropertyBufferFrameSize,
        ]
        var frames = parts.reduce(0) { total, part in
            let value: UInt32? = property(part, of: device, scope: kAudioObjectPropertyScopeOutput)
            return total + Double(value ?? 0)
        }
        // The first stream stands for all of them.
        if let stream: AudioObjectID = property(
            kAudioDevicePropertyStreams, of: device, scope: kAudioObjectPropertyScopeOutput),
            let value: UInt32 = property(kAudioStreamPropertyLatency, of: stream)
        {
            frames += Double(value)
        }
        let latency = frames / rate
    #else
        let session = AVAudioSession.sharedInstance()
        let latency = session.outputLatency + session.ioBufferDuration
    #endif
    return latency > 0 ? latency : nil
}

#if os(macOS)
    /// The first value of a property that holds plain numbers.
    private func property<Value: BitwiseCopyable & Numeric>(
        _ selector: AudioObjectPropertySelector, of object: AudioObjectID,
        scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal
    ) -> Value? {
        var address = AudioObjectPropertyAddress(
            mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
        var value = Value.zero
        var size = UInt32(MemoryLayout<Value>.size)
        guard AudioObjectGetPropertyData(object, &address, 0, nil, &size, &value) == noErr,
            size == MemoryLayout<Value>.size
        else { return nil }
        return value
    }
#endif
