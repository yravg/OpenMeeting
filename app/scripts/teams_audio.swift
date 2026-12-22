// Audio only. Never attach a screen output or expand the filter to other apps.
import Foundation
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
