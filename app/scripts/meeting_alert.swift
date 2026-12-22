import AppKit
import CoreAudio

@available(macOS 14.2, *)
func activeInputs() {
    var address = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyProcessObjectList,
                                            mScope: kAudioObjectPropertyScopeGlobal, mElement: 0)
    var size: UInt32 = 0
    let system = AudioObjectID(kAudioObjectSystemObject)
    guard AudioObjectGetPropertyDataSize(system,&address,0,nil,&size) == noErr else {exit(2)}
    var processes = [AudioObjectID](repeating:0,count:Int(size)/MemoryLayout<AudioObjectID>.size)
    guard AudioObjectGetPropertyData(system,&address,0,nil,&size,&processes) == noErr else {exit(2)}
    for process in processes {
        var running: UInt32 = 0
        address.mSelector = kAudioProcessPropertyIsRunningInput
        size = 4
        guard AudioObjectGetPropertyData(process,&address,0,nil,&size,&running) == noErr, running != 0 else {continue}
        address.mSelector = kAudioProcessPropertyBundleID
        var value: Unmanaged<CFString>?
        size = UInt32(MemoryLayout.size(ofValue:value))
        if AudioObjectGetPropertyData(process,&address,0,nil,&size,&value) == noErr, let value {
            let id = value.takeRetainedValue() as String
            print(id.hasPrefix("com.microsoft.teams2.") ? "com.microsoft.teams2" : id)
        }
    }
}

@MainActor final class MeetingAlert: NSObject {
    let panel = NSPanel(contentRect:NSRect(x:0,y:0,width:380,height:144),
                        styleMask:[.borderless,.nonactivatingPanel],backing:.buffered,defer:false)
    let status = NSTextField(labelWithString:"")
    let deadline: TimeInterval?
    init(_ app: String,_ seconds: Int) {
        deadline = seconds > 0 ? ProcessInfo.processInfo.systemUptime + Double(seconds) : nil
        super.init()
        panel.isOpaque=false
        panel.backgroundColor = .clear
        panel.hasShadow=true
        panel.level = .floating
        panel.hidesOnDeactivate=false
        panel.collectionBehavior=[.canJoinAllSpaces,.fullScreenAuxiliary,.ignoresCycle]
        panel.sharingType = .none
        let box = NSVisualEffectView(frame:panel.contentView!.bounds)
        box.material = .hudWindow
        box.state = .active
        box.wantsLayer=true
        box.layer?.cornerRadius=22
        box.layer?.masksToBounds=true
        box.layer?.borderWidth=1.5
        box.layer?.borderColor=NSColor.white.withAlphaComponent(0.4).cgColor
        box.appearance=NSAppearance(named:.darkAqua)
        panel.contentView=box
        func label(_ field:NSTextField,_ y:CGFloat,_ size:CGFloat){
            field.frame=NSRect(x:72,y:y,width:282,height:20)
            field.font = .systemFont(ofSize:size,weight:.semibold)
            field.textColor = .white
            box.addSubview(field)
        }
        let title=NSTextField(labelWithString:"MEETING DETECTED  By OpenMeeting")
        label(title,114,11)
        title.textColor=NSColor.white.withAlphaComponent(0.75)
        label(NSTextField(labelWithString:"Record  "+app),92,13)
        label(status,70,13)
        let image=NSImageView(frame:NSRect(x:18,y:80,width:42,height:42))
        image.image=NSImage(contentsOfFile:Bundle.main.bundlePath+"/Contents/Resources/app_icon.icns") ?? NSImage(systemSymbolName:"waveform.circle.fill",accessibilityDescription:"OpenMeeting")
        image.imageScaling = .scaleProportionallyUpOrDown
        box.addSubview(image)
        func button(_ title:String,_ rect:NSRect,_ action:Selector) {
            let b=NSButton(title:title,target:self,action:action)
            b.bezelStyle = .rounded
            b.frame=rect
            b.font = .systemFont(ofSize:13,weight:.medium)
            if title=="×" {b.isBordered=false}
            box.addSubview(b)
        }
        button("Start now",NSRect(x:14,y:15,width:172,height:42),#selector(start))
        button("Don't start yet",NSRect(x:194,y:15,width:172,height:42),#selector(skip))
        button("×",NSRect(x:350,y:114,width:26,height:26),#selector(skip))
        let frame=NSScreen.main!.visibleFrame
        panel.setFrameTopLeftPoint(NSPoint(x:frame.maxX-394,y:frame.maxY-12))
        tick()
        panel.orderFrontRegardless()
        Timer.scheduledTimer(timeInterval:0.2,target:self,selector:#selector(tick),userInfo:nil,repeats:true)
    }
    @objc func tick(){
        if getppid()==1 {exit(10)}
        if let deadline {
            let left=Int(ceil(deadline-ProcessInfo.processInfo.systemUptime))
            if left<=0 {exit(11)}
            status.stringValue="Recording starts in \(left)s"
        } else {status.stringValue="Start recording this meeting?"}
    }
    @objc func start(){exit(0)}
    @objc func skip(){exit(10)}
}

let args=CommandLine.arguments
if args.count==2 && args[1]=="--active" {
    if #available(macOS 14.2, *) {activeInputs();exit(0)}
    for app in NSWorkspace.shared.runningApplications {
        if let id=app.bundleIdentifier { print(id) }
    }
    exit(0)
}
guard args.count==3,let seconds=Int(args[2]) else {exit(2)}
MainActor.assumeIsolated {
let app=NSApplication.shared
app.setActivationPolicy(.accessory)
let alert=MeetingAlert(args[1],seconds)
withExtendedLifetime(alert) {app.run()}
}
