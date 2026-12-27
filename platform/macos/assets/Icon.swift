import AppKit

let out = URL(fileURLWithPath: CommandLine.arguments[1])
for base in [16,32,128,256,512] {
    for scale in [1,2] {
        let side = base * scale
        let image = NSBitmapImageRep(bitmapDataPlanes:nil,pixelsWide:side,pixelsHigh:side,bitsPerSample:8,samplesPerPixel:4,hasAlpha:true,isPlanar:false,colorSpaceName:.deviceRGB,bytesPerRow:0,bitsPerPixel:0)!
        let context = NSGraphicsContext(bitmapImageRep:image)!
        NSGraphicsContext.current = context
        let g = context.cgContext
        g.scaleBy(x:CGFloat(side)/1024,y:CGFloat(side)/1024)
        let shape = NSBezierPath(roundedRect:NSRect(x:96,y:96,width:832,height:832),xRadius:190,yRadius:190)
        g.saveGState()
        g.setShadow(offset:CGSize(width:0,height:-16),blur:28,color:NSColor.black.withAlphaComponent(0.23).cgColor)
        NSColor.black.setFill()
        shape.fill()
        g.restoreGState()
        NSGradient(colors:[NSColor(srgbRed:0.21,green:0.56,blue:1,alpha:1), NSColor(srgbRed:0.08,green:0.24,blue:0.68,alpha:1), NSColor(srgbRed:0.025,green:0.09,blue:0.36,alpha:1)])!.draw(in:shape,angle:-60)
        NSColor.white.withAlphaComponent(0.34).setStroke()
        shape.lineWidth=6; shape.stroke()
        let frame = NSBezierPath(roundedRect:NSRect(x:223,y:352,width:578,height:385),xRadius:62,yRadius:62)
        NSColor.white.setStroke(); frame.lineWidth=46; frame.stroke()
        let foot = NSBezierPath(roundedRect:NSRect(x:384,y:248,width:256,height:42),xRadius:21,yRadius:21)
        NSColor.white.setFill(); foot.fill()
        let pulse = NSBezierPath()
        pulse.move(to:CGPoint(x:319,y:536))
        for (x,y) in [(406,536),(458,647),(542,445),(606,563),(635,536),(704,536)] {
            pulse.line(to:CGPoint(x:x,y:y))
        }
        NSColor(srgbRed:0.34,green:1,blue:0.85,alpha:1).setStroke()
        pulse.lineWidth=42; pulse.lineCapStyle = .round; pulse.lineJoinStyle = .round; pulse.stroke()
        NSGraphicsContext.current = nil
        let filename = "icon_\(base)x\(base)" + (scale == 2 ? "@2x" : "") + ".png"
        try image.representation(using:.png,properties:[:])!.write(to:out.appendingPathComponent(filename))
    }
}
