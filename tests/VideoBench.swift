// Reads video-feed stdout. Keep only aggregate data, never write frames to disk.
import Foundation

@main struct VideoBench {
    static func main() throws {
        let decoder = VideoDecoder()
        let start = ProcessInfo.processInfo.systemUptime
        var n = 0, bytes = 0, keys = 0
        var first = 0.0, capture = 0.0, encode = 0.0, receive = 0.0, decode = 0.0
        var prev = 0.0, gaps = [Double]()
        while let line = readLine() {
            let parts = line.split(separator:" ", maxSplits:1)
            guard parts.count == 2, let data = Data(base64Encoded:String(parts[1])) else { throw LabError("无效输入") }
            let m = try JSONDecoder().decode(VideoStats.self, from:Data(parts[0].utf8))
            let begin = ProcessInfo.processInfo.systemUptime
            let image = try autoreleasepool {
                try decoder.decode(data, size:CGSize(width:m.width,height:m.height))
            }
            guard let image else {continue}
            let now = ProcessInfo.processInfo.systemUptime
            if first == 0 {first = now; prev = now; continue}
            gaps.append((now - prev)*1000)
            prev = now
            n += 1
            if image.sync { keys += 1 }
            bytes += data.count
            capture += Double(m.capture_us)/1000
            encode += Double(m.encode_us)/1000
            receive += Double(m.receive_us)/1000
            decode += (now-begin)*1000
            let elapsed = now - first
            if elapsed >= 6 {
                let count = Double(n)
                let values:[String:Any] = [
                    "width":m.width, "height":m.height, "frames":n, "sync":keys,
                    "fps":count/elapsed, "Mbps":Double(bytes)*8/elapsed/1e6,
                    "hw_encode":m.hw, "hw_decode":decoder.hardware, "wgc":m.wgc,
                    "first_ms":(first-start)*1000, "p95_gap_ms":gaps.sorted()[Int(count*0.95)],
                    "capture_ms":capture/count, "encoder_call_ms":encode/count,
                    "receive_ms":receive/count, "decode_ms":decode/count]
                print(String(decoding:try JSONSerialization.data(withJSONObject:values,options:.sortedKeys),as:UTF8.self))
                return
            }
        }
        throw LabError("视频提前结束，已解码 \(n) 帧")
    }
}
