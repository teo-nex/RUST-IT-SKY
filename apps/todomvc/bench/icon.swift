import AppKit
let out=URL(fileURLWithPath:CommandLine.arguments[1])
for size in [16,32,128,256,512] {
    for scale in [1,2] {
        let n=size*scale
        let image=NSBitmapImageRep(bitmapDataPlanes:nil,pixelsWide:n,pixelsHigh:n,bitsPerSample:8,samplesPerPixel:4,hasAlpha:true,isPlanar:false,colorSpaceName:.deviceRGB,bytesPerRow:0,bitsPerPixel:0)!
        NSGraphicsContext.saveGraphicsState()
        let ctx=NSGraphicsContext(bitmapImageRep:image)!
        NSGraphicsContext.current=ctx
        ctx.cgContext.scaleBy(x:CGFloat(n)/1024,y:CGFloat(n)/1024)
        let rect=NSRect(x:84,y:84,width:856,height:856)
        let border=NSBezierPath(roundedRect:rect,xRadius:194,yRadius:194)
        let c1=NSColor(srgbRed:0.80,green:0.34,blue:0.21,alpha:1)
        let c2=NSColor(srgbRed:0.61,green:0.18,blue:0.11,alpha:1)
        NSGradient(starting:c1,ending:c2)!.draw(in:border,angle:-90)
        let mark=NSBezierPath()
        mark.move(to:NSPoint(x:282,y:508))
        mark.line(to:NSPoint(x:440,y:350))
        mark.line(to:NSPoint(x:745,y:681))
        mark.lineWidth=86
        mark.lineCapStyle = .round
        mark.lineJoinStyle = .round
        NSColor.white.setStroke()
        mark.stroke()
        NSGraphicsContext.restoreGraphicsState()
        let name="icon_\(size)x\(size)"+(scale==1 ? "" : "@2x")+".png"
        try image.representation(using:.png,properties:[:])!.write(to:out.appendingPathComponent(name))
    }
}
