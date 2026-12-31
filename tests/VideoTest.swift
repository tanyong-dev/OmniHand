// Compile with Runner.swift and Video.swift. Accepts the two Annex B test streams.
import Foundation
#if CHECK_PLAYBACK
import AppKit
#endif

@main struct VideoTest {
    static func main() throws {
        let decoder=VideoDecoder()
        #if CHECK_PLAYBACK
        let feed=LiveFeed()
        let began=Date()
        #endif
        let video=try Data(contentsOf:URL(fileURLWithPath:CommandLine.arguments[1]))
        let chunks=VideoDecoder.nals(video)
        let long=CommandLine.arguments[1].hasSuffix("scale.h264")
        let size=long ? CGSize(width:1280,height:720) : CGSize(width:960,height:540)
        let start=Date()
        var frame=Data(),count=0,key=Data()
        func consume() throws {
            if let image=try decoder.decode(frame,size:size) {
                precondition(image.image.width==Int(size.width) && image.image.height==Int(size.height))
                if image.sync {key=image.packet}
                #if CHECK_PLAYBACK
                feed.add(.init(time:began.addingTimeInterval(Double(count)/30.0),jpeg:Data(),cpu:nil,gpu:nil,log:nil,video:image.packet,sync:image.sync,size:size))
                #endif
                count+=1
            }
            frame.removeAll()
        }
        for nal in chunks {
            if nal[0]&31==9 && !frame.isEmpty {try consume()}
            frame.append(contentsOf:[0,0,0,1]);frame.append(nal)
        }
        try consume()
        precondition(count == (long ? 120 : 12))
        let seek=try VideoDecoder().decode(key,size:size)
        precondition(seek != nil)
        #if CHECK_PLAYBACK
        func finishSeek() {
            let deadline=Date().addingTimeInterval(4)
            while feed.seeking && Date()<deadline {
                RunLoop.main.run(until:Date().addingTimeInterval(0.015))
            }
            precondition(!feed.seeking && feed.jpeg != nil && feed.error.isEmpty)
        }
        feed.pause()
        finishSeek()
        feed.position=1
        feed.position=5
        precondition(feed.seeking && feed.jpeg==nil && feed.image != nil)
        finishSeek()
        let reply=try LiveFeed.replay(feed.history(0))
        precondition(reply["readOnly"] as? Bool==true && reply["jpeg"] is String && reply["frame"]==nil)
        if CommandLine.arguments.contains("--flash") {
            func brightness(_ index:Int) throws -> CGFloat {
                let ms=Int((Double(count-1-index)*1000/30).rounded())
                let v=try LiveFeed.replay(feed.history(ms))
                let bitmap=NSBitmapImageRep(data:Data(base64Encoded:v["jpeg"] as! String)!)!
                return bitmap.colorAt(x:bitmap.pixelsWide/2,y:bitmap.pixelsHigh/2)!.usingColorSpace(.deviceRGB)!.redComponent
            }
            let before=try brightness(44),flash=try brightness(45),after=try brightness(46)
            precondition(before<0.1 && flash>0.9 && after<0.1)
            print("PASS isolated white frame at 1.500s, adjacent frames black")
            feed.position=44
            finishSeek()
            let click=PreviewGesture(image:feed.picture!,time:Date(),start:CGPoint(x:0.5,y:0.5),action:.click)
            func snapshot() -> Shot {
                let frame=feed.picture!
                let png=NSBitmapImageRep(cgImage:frame).representation(using:.png,properties:[:])!
                return Shot(meta:.init(frame:"test",width:frame.width,height:frame.height),data:png)
            }
            _ = try click.payload(for:snapshot())
            feed.position=45
            finishSeek()
            precondition((try? click.payload(for:snapshot())) == nil)
            print("PASS decoded H.264 matches a fresh PNG and rejects the changed frame")
        }
        feed.togglePlayback()
        let end=Date().addingTimeInterval(6)
        while feed.playing && Date()<end {RunLoop.main.run(until:Date().addingTimeInterval(0.01))}
        precondition(!feed.playing && feed.position==count-1 && feed.error.isEmpty && feed.jpeg != nil)
        print("PASS H264 replay through last frame and historical JPEG")
        feed.position=3
        feed.stop()
        RunLoop.main.run(until:Date().addingTimeInterval(0.12))
        precondition(feed.image==nil && feed.frames.isEmpty && !feed.seeking)
        print("PASS paused replay, superseded seek, frame save guard, clearing")
        #endif
        print("PASS frames=\(count) hardware=\(decoder.hardware) sync_seek=true time=\(Date().timeIntervalSince(start))")
    }
}
