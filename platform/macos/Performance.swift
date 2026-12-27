import SwiftUI

func bytes(_ n: Int64) -> String { ByteCountFormatter.string(fromByteCount: n, countStyle: .memory) }
func percent(_ value: Double?) -> String { value.map { String(format: "%.1f%%", $0) } ?? "—" }

struct Performance: View {
    let channel: Channel
    let live: LiveFeed
    let logs: Channel
    var body: some View {
        if let sample = channel.samples.last {
            let span = max(1, Int(sample.id.timeIntervalSince(channel.samples.first!.id).rounded(.up)))
            let current = sample.current
            HStack(spacing: 12) {
                Label("\(sample.device.os == "darwin" ? "macOS" : sample.device.os) · \(sample.device.arch) · \(sample.device.logicalCpus) 核", systemImage: "cpu")
                Spacer()
                TimelineView(.periodic(from: Date(), by: 1)) { tick in
                    Text(channel.phase == .idle ? "最后采样" : tick.date.timeIntervalSince(sample.id) > 3 ? "数据延迟" : "最近 \(span) 秒")
                }
                Text(sample.id, style: .time).monospacedDigit()
            }.foregroundStyle(.secondary)
            HStack(spacing: 16) {
                Graph(title: "CPU", icon: "cpu", color: .blue, samples: channel.samples, value: { $0.cpuPercent })
                Graph(title: "内存", icon: "memorychip", color: .teal, samples: channel.samples, value: { $0.memory })
            }
            HStack {
                Label("内存用量",systemImage: "square.stack.3d.up").font(.headline)
                Spacer()
                Text("\(bytes(current.usedBytes)) / \(bytes(current.totalBytes))").monospacedDigit()
            }.panel()
            HStack {
                Label("专用显存占用",systemImage:"memorychip")
                Text(current.dedicatedUsedBytes.map(bytes) ?? "—")
                Spacer()
                Label("应用上报 FPS",systemImage:"speedometer")
                TimelineView(.periodic(from:Date(),by:1)){_ in
                    Text(logs.appFPS.map{String(format:"%.1f",$0)} ?? "—")
                }
                Spacer()
                Label("预览 FPS",systemImage:"film")
                TimelineView(.periodic(from:Date(),by:1)){_ in
                    Text(live.fps.map{String(format:"%.1f",$0)} ?? "—")
                }
            }.monospacedDigit().panel()
            if current.gpus.isEmpty {
                Label("系统未提供显卡指标",systemImage: "display").foregroundStyle(.secondary).panel()
            }
            ForEach(current.gpus.indices, id: \.self) { i in
                let gpu = current.gpus[i]
                Graph(title: gpu.model, icon: "display", color: .purple, samples: channel.samples, value: {
                    $0.gpus.indices.contains(i) && $0.gpus[i].model == gpu.model ? $0.gpus[i].usagePercent : nil
                }, detail: gpu.dedicatedBytes.map { "显存容量 " + bytes($0) } ?? "")
            }
        } else {
            ContentUnavailableView(channel.busy ? "等待首个样本" : "暂无性能数据", systemImage: "chart.xyaxis.line")
                .frame(height: 210)
        }
    }
}

struct Graph: View {
    let title, icon: String
    let color: Color
    let samples: [Snapshot]
    let value: (Snapshot.Sample) -> Double?
    var detail = ""
    var body: some View {
        let points = samples.compactMap { sample in value(sample.current).map { (sample.id, $0) } }
        let latest = samples.last.flatMap { value($0.current) }
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label(title, systemImage: icon).font(.headline).lineLimit(1)
                Spacer()
                Text(detail).font(.caption).foregroundStyle(.secondary)
            }
            HStack(alignment: .lastTextBaseline) {
                Text(percent(latest)).font(.system(size: 29, weight: .semibold, design: .rounded)).monospacedDigit()
                Spacer()
                if let high = points.map(\.1).max() {
                    Text("峰值 " + percent(high)).font(.callout).foregroundStyle(.secondary).monospacedDigit()
                } else { Text("利用率不可用").foregroundStyle(.secondary) }
            }
            if !points.isEmpty {
                Canvas { context, size in
                    let h = size.height - 6, w = size.width - 6
                    for y in [3.0, h/2+3, h+3] {
                        var line = Path()
                        line.move(to: CGPoint(x: 0,y: y)); line.addLine(to: CGPoint(x: size.width,y: y))
                        context.stroke(line, with: .color(.secondary.opacity(0.22)), style: StrokeStyle(lineWidth: 0.7, dash: [4,3]))
                    }
                    let last = samples.last!.id
                    let span = max(5, last.timeIntervalSince(samples.first!.id))
                    var prev: (Date, CGPoint)?
                    for (date, number) in points {
                        let p = CGPoint(x: 3+w*(1+date.timeIntervalSince(last)/span), y: 3+h*(1-number/100))
                        if let (before, a) = prev, date.timeIntervalSince(before) < 3 {
                            var stroke = Path()
                            stroke.move(to: a); stroke.addLine(to: p)
                            context.stroke(stroke, with: .color(color), style: StrokeStyle(lineWidth: 2, lineCap: .round))
                            stroke.addLine(to: CGPoint(x:p.x,y:h+3)); stroke.addLine(to: CGPoint(x:a.x,y:h+3))
                            context.fill(stroke, with: .linearGradient(Gradient(colors: [color.opacity(0.35), color.opacity(0.04)]), startPoint: .zero, endPoint: CGPoint(x:0,y:h)))
                        }
                        prev = (date,p)
                    }
                    if let p = prev?.1 {
                        context.fill(Path(ellipseIn: CGRect(x:p.x-3,y:p.y-3,width:6,height:6)),with: .color(color))
                    }
                }.frame(height: 100).accessibilityHidden(true)
            }
        }.panel()
    }
}
