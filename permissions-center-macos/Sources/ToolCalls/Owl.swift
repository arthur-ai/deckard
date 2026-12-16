import AppKit

/// The owl from owl.svg (viewBox 0 -1 91 96), drawn as a template image so the
/// menu bar tints it for light and dark mode. Drawn from the same shapes
/// rather than loaded, since NSImage reads SVG only on newer macOS.
enum Owl {
    static func image(height: CGFloat = 16) -> NSImage {
        let scale = height / 96
        let image = NSImage(size: NSSize(width: 91 * scale, height: height), flipped: true) { _ in
            let t = NSAffineTransform()
            t.scale(by: scale)
            t.translateX(by: 0, yBy: 1)     // the viewBox starts at y = -1
            t.concat()
            NSColor.black.set()

            let head: [(CGFloat, CGFloat)] = [
                (10.5, 3), (27.5, 14.8), (45.5, 11), (63.5, 14.8), (80.5, 3), (76, 22.5), (86.5, 29),
                (86, 48.5), (81.5, 70), (68, 84), (45.5, 91.5), (23, 84), (9.5, 70), (5, 48.5),
                (4.5, 29), (15, 22.5),
            ]
            let outline = NSBezierPath()
            outline.move(to: NSPoint(x: head[0].0, y: head[0].1))
            for (x, y) in head.dropFirst() { outline.line(to: NSPoint(x: x, y: y)) }
            outline.close()
            for cx in [30, 61] as [CGFloat] {
                outline.appendOval(in: NSRect(x: cx - 11, y: 36.5 - 11, width: 22, height: 22))
            }
            outline.lineWidth = 6
            outline.lineJoinStyle = .round
            outline.lineCapStyle = .round
            outline.stroke()

            for cx in [30, 61] as [CGFloat] {
                NSBezierPath(ovalIn: NSRect(x: cx - 5, y: 37 - 5, width: 10, height: 10)).fill()
            }
            let beak = NSBezierPath()
            beak.move(to: NSPoint(x: 40.5, y: 50))
            beak.line(to: NSPoint(x: 50.5, y: 50))
            beak.line(to: NSPoint(x: 45.5, y: 61))
            beak.close()
            beak.fill()
            return true
        }
        image.isTemplate = true
        return image
    }
}
