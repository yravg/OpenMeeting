// Audio only. Never attach a screen output or expand the filter to other apps.
import Foundation
import CoreAudio
import AppKit

// The bundle-ID filter also covers Teams' media and WebView helper processes.
// Never use a global tap or change the default output device.
@available(macOS 26.0, *)
final class TeamsTap {
    let file: FileHandle
    private let queue = DispatchQueue(label: "ai.openmeeting.audio")
    private var tap = AudioObjectID(kAudioObjectUnknown)
    private var device = AudioObjectID(kAudioObjectUnknown)
    private var callback: AudioDeviceIOProcID?
    private var recording = false
    private var origin: Double?
    private var paused: Double?
    private var cursor = 0
    init(_ path: String) throws { file = try FileHandle(forWritingTo: URL(fileURLWithPath: path)) }
    func check(_ status: OSStatus, _ operation: String) throws {
        if status != noErr {
            throw NSError(domain:"Teams audio",code:Int(status),userInfo:[NSLocalizedDescriptionKey:
                "Teams audio could not \(operation) (\(status)). Check System Audio Recording Only permission for OpenMeeting."])
        }
    }
    func run() throws {
        let ids = ["com.microsoft.teams2","com.microsoft.teams","com.microsoft.teams2.modulehost","com.microsoft.teams2.helper"]
        guard ids.prefix(2).contains(where:{ !NSRunningApplication.runningApplications(withBundleIdentifier:$0).isEmpty }) else {
            print("Open the Microsoft Teams desktop app first."); return
        }
        let desc = CATapDescription(monoMixdownOfProcesses: [])
        desc.bundleIDs = ids
        desc.isProcessRestoreEnabled = true
        desc.name = "OpenMeeting Teams Audio"
        desc.isPrivate = true
        desc.muteBehavior = .unmuted
        try check(AudioHardwareCreateProcessTap(desc, &tap),"start the Teams tap")
        defer { AudioHardwareDestroyProcessTap(tap) }
        let aggregate: [String:Any] = [
            kAudioAggregateDeviceNameKey:"OpenMeeting Teams Audio",
            kAudioAggregateDeviceUIDKey:UUID().uuidString,
            kAudioAggregateDeviceIsPrivateKey:true,
            kAudioAggregateDeviceTapAutoStartKey:true,
            kAudioAggregateDeviceTapListKey:[[kAudioSubTapUIDKey:desc.uuid.uuidString,kAudioSubTapDriftCompensationKey:true]]
        ]
        try check(AudioHardwareCreateAggregateDevice(aggregate as CFDictionary,&device),"open the audio stream")
        defer { AudioHardwareDestroyAggregateDevice(device) }
        var address = AudioObjectPropertyAddress(mSelector:kAudioDevicePropertyNominalSampleRate,mScope:kAudioObjectPropertyScopeGlobal,mElement:0)
        var rate: Double = 0
        var size = UInt32(MemoryLayout<Double>.size)
        try check(AudioObjectGetPropertyData(device,&address,0,nil,&size,&rate),"read the sample rate")
        guard rate > 0 else { print("No Teams sample rate available."); return }
        let sampleRate = rate
        try check(AudioDeviceCreateIOProcIDWithBlock(&callback,device,queue) { [weak self] _,buffers,time,_,_ in
            guard let self, self.recording, self.paused == nil, let origin=self.origin else {return}
            let buffer=buffers.pointee.mBuffers
            guard let data=buffer.mData,buffer.mNumberChannels==1 else {return}
            let samples=data.assumingMemoryBound(to:Float.self)
            let count=Int(buffer.mDataByteSize)/4
            let elapsed=Double(AudioConvertHostTimeToNanos(time.pointee.mHostTime))*1e-9-origin
            guard elapsed >= -1, elapsed < 86400 else {return}
            let base=Int((elapsed*16000).rounded())
            let end=base+Int((Double(count)*16000/sampleRate).rounded())
            let begin=max(self.cursor,base)
            guard end>begin else {return}
            var pcm=[Int16]()
            pcm.reserveCapacity(end-begin)
            for i in begin..<end {
                let first=Int(Double(i-base)*sampleRate/16000)
                let last=min(count,max(first+1,Int(Double(i+1-base)*sampleRate/16000)))
                guard first<last else {break}
                var v:Float=0
                for j in first..<last {v+=samples[j]}
                pcm.append(Int16(max(-1,min(1,v/Float(last-first)))*32767))
            }
            do {
                if begin>self.cursor {try self.file.seek(toOffset:UInt64(begin*2))}
                try self.file.write(contentsOf:pcm.withUnsafeBytes{Data($0)})
                self.cursor=begin+pcm.count
            } catch {exit(6)}
        },"create an audio callback")
        defer { if let callback {AudioDeviceDestroyIOProcID(device,callback)} }
        try check(AudioDeviceStart(device,callback),"start audio capture")
        defer {AudioDeviceStop(device,callback)}
        print("READY");fflush(stdout)
        while let command=readLine(){
            queue.sync {
                let now=Double(AudioConvertHostTimeToNanos(AudioGetCurrentHostTime()))*1e-9
                if command=="START" {origin=now;recording=true}
                if command=="PAUSE",paused==nil {paused=now}
                if command=="RESUME",let then=paused {origin=(origin ?? now)+now-then;paused=nil}
            }
        }
        queue.sync {recording=false}
        try file.close()
    }
}

import ScreenCaptureKit
import CoreMedia
import AudioToolbox

@available(macOS 13.0, *)
final class TeamsSink: NSObject, SCStreamOutput, SCStreamDelegate {
    let file: FileHandle
    var origin: Double?
    var cursor = 0
    var pausedAt: Double?
    init(_ file: FileHandle) { self.file = file }
    func stream(_ stream: SCStream, didStopWithError error: Error) {
        fputs("Teams audio stopped: \(error.localizedDescription)\n", stderr)
        exit(3)
    }
    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer,
                of type: SCStreamOutputType) {
        guard pausedAt == nil, type == .audio, let origin, sample.isValid, sample.numSamples > 0 else { return }
        guard let desc = sample.formatDescription,
              let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(desc)?.pointee,
              asbd.mSampleRate == 16000, asbd.mChannelsPerFrame == 1,
              asbd.mBitsPerChannel == 32, asbd.mFormatFlags & kAudioFormatFlagIsFloat != 0,
              let block = sample.dataBuffer else { exit(4) }
        let time = sample.presentationTimeStamp.seconds - origin
        guard time.isFinite, time >= -1, time < 86400 else { return }
        let index = Int((time * 16000).rounded())
        let skip = max(0, cursor - index)
        guard skip < sample.numSamples else { return }
        var values = [Float](repeating: 0, count: sample.numSamples)
        let status = values.withUnsafeMutableBytes { bytes in
            CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: bytes.count, destination: bytes.baseAddress!)
        }
        guard status == noErr else { exit(5) }
        let pcm = values.dropFirst(skip).map { Int16(max(-1, min(1, $0)) * 32767) }
        do {
            if index > cursor { try file.seek(toOffset: UInt64(index * 2)) }
            try file.write(contentsOf: pcm.withUnsafeBytes { Data($0) })
            cursor = max(cursor, index) + pcm.count
        } catch { exit(6) }
    }
}

@main struct TeamsAudio {
    static func main() async {
        guard #available(macOS 13.0, *), CommandLine.arguments.count == 2 else { exit(2) }
        if #available(macOS 26.0, *) {
            do {try TeamsTap(CommandLine.arguments[1]).run()}
            catch {print(error.localizedDescription);exit(1)}
            return
        }
        do {
            let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: false)
            let teams = content.applications.filter {
                ["com.microsoft.teams", "com.microsoft.teams2"].contains($0.bundleIdentifier.lowercased())
            }
            guard let display = content.displays.first, !teams.isEmpty else {
                print("Open the Microsoft Teams desktop app first."); exit(2)
            }
            let filter = SCContentFilter(display: display, including: teams, exceptingWindows: [])
            let config = SCStreamConfiguration()
            config.capturesAudio = true
            config.sampleRate = 16000
            config.channelCount = 1
            config.excludesCurrentProcessAudio = true
            config.width = 16
            config.height = 16
            config.minimumFrameInterval = CMTime(value: 1, timescale: 1)
            let queue = DispatchQueue(label: "app.openmeeting.teams")
            let file = try FileHandle(forWritingTo: URL(fileURLWithPath: CommandLine.arguments[1]))
            let sink = TeamsSink(file)
            let stream = SCStream(filter: filter, configuration: config, delegate: sink)
            try stream.addStreamOutput(sink, type: .audio, sampleHandlerQueue: queue)
            try await stream.startCapture()
            print("READY"); fflush(stdout)
            await Task.detached {
                if readLine() == "START" {
                    queue.sync { sink.origin = CMClockGetTime(CMClockGetHostTimeClock()).seconds }
                    while let command = readLine() {
                        queue.sync {
                            let now = CMClockGetTime(CMClockGetHostTimeClock()).seconds
                            if command == "PAUSE", sink.pausedAt == nil { sink.pausedAt = now }
                            if command == "RESUME", let pause = sink.pausedAt {
                                sink.origin = (sink.origin ?? now) + now - pause
                                sink.pausedAt = nil
                            }
                        }
                    }
                    queue.sync { sink.origin = nil }
                }
            }.value
            try await stream.stopCapture()
            queue.sync {}
            try file.close()
        } catch {
            print("Teams audio unavailable. Check Screen & System Audio Recording permission for OpenMeeting. \(error.localizedDescription)")
            exit(1)
        }
    }
}
