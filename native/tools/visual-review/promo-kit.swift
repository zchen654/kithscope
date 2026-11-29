// Promo helpers for promo.py; development only, never shipped.
//
//   promo-kit record WINDOW_ID SECONDS OUT.mov
//       One window at 60 fps and backing scale through ScreenCaptureKit: the
//       window alone (it may be covered), without its shadow or the cursor.
//   promo-kit still WINDOW_ID OUT.png
//       One lossless picture of that window, as the recordings frame it.
//   promo-kit text OUT.png POINTS WEIGHT HEX TEXT
//       TEXT in the system font (SF Pro) at POINTS and WEIGHT (regular,
//       medium, semibold, bold, heavy, black), colour HEX, on transparency.
//   promo-kit overlay EVENTS.json OUT.mov
//       A transparent ProRes 4444 layer the size of a recording: the system
//       arrow gliding between the recorded pointer events and a ripple on each
//       click (EVENTS.json: width,
//       height, scale, seconds, events [{t, kind: click|key|point, x, y, label}]
//       in window points from the top left).
import AppKit
import AVFoundation
import CoreMedia
import Foundation
import ScreenCaptureKit

_ = NSApplication.shared
let args = CommandLine.arguments

func fail(_ message: String) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(2)
}

final class Recorder: NSObject, SCStreamOutput {
    let writer: AVAssetWriter
    let input: AVAssetWriterInput
    var started = false
    init(url: URL, width: Int, height: Int) throws {
        writer = try AVAssetWriter(outputURL: url, fileType: .mov)
        input = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.hevc,
            AVVideoWidthKey: width, AVVideoHeightKey: height,
            AVVideoCompressionPropertiesKey: [AVVideoAverageBitRateKey: 60_000_000],
        ])
        input.expectsMediaDataInRealTime = true
        writer.add(input)
    }
    func stream(_ stream: SCStream, didOutputSampleBuffer buffer: CMSampleBuffer, of type: SCStreamOutputType) {
        // Only complete frames: an idle window delivers none, and the
        // composer holds the last one.
        guard type == .screen, buffer.isValid,
              let info = CMSampleBufferGetSampleAttachmentsArray(buffer, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
              let raw = info.first?[.status] as? Int, SCFrameStatus(rawValue: raw) == .complete else { return }
        if !started {
            writer.startWriting()
            writer.startSession(atSourceTime: buffer.presentationTimeStamp)
            started = true
        }
        if input.isReadyForMoreMediaData { input.append(buffer) }
    }
}

func record(windowID: UInt32, seconds: Double, out: URL) {
    try? FileManager.default.removeItem(at: out)
    let done = DispatchSemaphore(value: 0)
    Task {
        do {
            let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
            guard let window = content.windows.first(where: { $0.windowID == windowID }) else { fail("no window \(windowID)") }
            let filter = SCContentFilter(desktopIndependentWindow: window)
            let config = SCStreamConfiguration()
            let scale = Int(filter.pointPixelScale)
            config.width = Int(window.frame.width) * scale
            config.height = Int(window.frame.height) * scale
            config.minimumFrameInterval = CMTime(value: 1, timescale: 60)
            config.showsCursor = false
            config.ignoreShadowsSingleWindow = true
            config.pixelFormat = kCVPixelFormatType_32BGRA
            config.queueDepth = 8
            let recorder = try Recorder(url: out, width: config.width, height: config.height)
            let stream = SCStream(filter: filter, configuration: config, delegate: nil)
            try stream.addStreamOutput(recorder, type: .screen, sampleHandlerQueue: DispatchQueue(label: "frames"))
            try await stream.startCapture()
            // Ready: the driver starts its steps once this line is out.
            print("recording", config.width, config.height)
            fflush(stdout)
            try await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
            try await stream.stopCapture()
            recorder.input.markAsFinished()
            await recorder.writer.finishWriting()
        } catch {
            fail("error: \(error)")
        }
        done.signal()
    }
    done.wait()
}

func still(windowID: UInt32, out: URL) {
    let done = DispatchSemaphore(value: 0)
    Task {
        do {
            let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
            guard let window = content.windows.first(where: { $0.windowID == windowID }) else { fail("no window \(windowID)") }
            let filter = SCContentFilter(desktopIndependentWindow: window)
            let config = SCStreamConfiguration()
            let scale = Int(filter.pointPixelScale)
            config.width = Int(window.frame.width) * scale
            config.height = Int(window.frame.height) * scale
            config.showsCursor = false
            config.ignoreShadowsSingleWindow = true
            let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
            let rep = NSBitmapImageRep(cgImage: image)
            guard let png = rep.representation(using: .png, properties: [:]) else { fail("no png") }
            try png.write(to: out)
        } catch {
            fail("error: \(error)")
        }
        done.signal()
    }
    done.wait()
}

func text(out: URL, points: CGFloat, weight: String, hex: String, string: String) {
    let weights: [String: NSFont.Weight] = ["regular": .regular, "medium": .medium, "semibold": .semibold,
                                            "bold": .bold, "heavy": .heavy, "black": .black]
    guard let w = weights[weight], let rgb = UInt32(hex.trimmingCharacters(in: ["#"]), radix: 16) else { fail("bad weight or colour") }
    let colour = NSColor(srgbRed: CGFloat((rgb >> 16) & 255) / 255, green: CGFloat((rgb >> 8) & 255) / 255,
                         blue: CGFloat(rgb & 255) / 255, alpha: 1)
    let paragraph = NSMutableParagraphStyle()
    paragraph.alignment = .center
    let attributed = NSAttributedString(string: string, attributes: [
        .font: NSFont.systemFont(ofSize: points, weight: w), .foregroundColor: colour,
        .kern: points >= 100 ? -points * 0.015 : 0, .paragraphStyle: paragraph,
    ])
    let bounds = attributed.boundingRect(with: NSSize(width: 4000, height: 4000), options: [.usesLineFragmentOrigin])
    let size = NSSize(width: ceil(bounds.width) + 8, height: ceil(bounds.height) + 8)
    guard let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
                                     bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                     colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0) else { fail("no bitmap") }
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    attributed.draw(with: NSRect(x: 4, y: 4, width: bounds.width, height: bounds.height), options: [.usesLineFragmentOrigin])
    NSGraphicsContext.restoreGraphicsState()
    guard let png = rep.representation(using: .png, properties: [:]) else { fail("no png") }
    do { try png.write(to: out) } catch { fail("write: \(error)") }
}


struct Event: Decodable { let t: Double; let kind: String; let x: Double?; let y: Double?; let label: String? }
struct Spec: Decodable { let width: Int; let height: Int; let scale: Double; let seconds: Double; let events: [Event] }

func smooth(_ p: Double) -> Double { let q = min(max(p, 0), 1); return q * q * (3 - 2 * q) }

func overlay(spec: Spec, out: URL) {
    try? FileManager.default.removeItem(at: out)
    let fps = 60.0
    guard let writer = try? AVAssetWriter(outputURL: out, fileType: .mov) else { fail("writer") }
    let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
        AVVideoCodecKey: AVVideoCodecType.proRes4444, AVVideoWidthKey: spec.width, AVVideoHeightKey: spec.height])
    let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
        kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
        kCVPixelBufferWidthKey as String: spec.width, kCVPixelBufferHeightKey as String: spec.height])
    writer.add(input)
    writer.startWriting()
    writer.startSession(atSourceTime: .zero)
    let s = spec.scale
    let pointer = spec.events.filter { $0.kind != "key" && $0.x != nil }
    let clicks = spec.events.filter { $0.kind == "click" }
    let arrow = NSCursor.arrow.image
    let hot = NSCursor.arrow.hotSpot
    // Where the pointer is at `t`: it rests at each event and glides (0.5 s,
    // eased) into the next one, arriving just before it.
    func position(_ t: Double) -> CGPoint? {
        guard let first = pointer.first else { return nil }
        var at = CGPoint(x: first.x!, y: first.y!)
        for (i, e) in pointer.enumerated() where i > 0 {
            let glide = 0.5, arrive = e.t - 0.06
            let p = smooth((t - (arrive - glide)) / glide)
            let from = at, to = CGPoint(x: e.x!, y: e.y!)
            if t < arrive - glide { return at }
            at = p >= 1 ? to : CGPoint(x: from.x + (to.x - from.x) * p, y: from.y + (to.y - from.y) * p)
            if p < 1 { return at }
        }
        return at
    }
    let frames = Int(spec.seconds * fps)
    for n in 0..<frames {
        let t = Double(n) / fps
        while !input.isReadyForMoreMediaData { usleep(1000) }
        var buffer: CVPixelBuffer?
        CVPixelBufferPoolCreatePixelBuffer(nil, adaptor.pixelBufferPool!, &buffer)
        guard let buffer else { fail("buffer") }
        CVPixelBufferLockBaseAddress(buffer, [])
        let cg = CGContext(data: CVPixelBufferGetBaseAddress(buffer), width: spec.width, height: spec.height,
                           bitsPerComponent: 8, bytesPerRow: CVPixelBufferGetBytesPerRow(buffer),
                           space: CGColorSpace(name: CGColorSpace.sRGB)!,
                           bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)!
        cg.clear(CGRect(x: 0, y: 0, width: spec.width, height: spec.height))
        // Top-left origin in points, as the events are.
        cg.translateBy(x: 0, y: CGFloat(spec.height))
        cg.scaleBy(x: s, y: -s)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: cg, flipped: true)
        for c in clicks where t >= c.t && t < c.t + 0.55 {
            let p = (t - c.t) / 0.55
            let r = 10 + 26 * smooth(p)
            cg.setStrokeColor(NSColor(srgbRed: 0.5, green: 0.9, blue: 0.72, alpha: 0.85 * (1 - p)).cgColor)
            cg.setLineWidth(3)
            cg.strokeEllipse(in: CGRect(x: c.x! - r, y: c.y! - r, width: 2 * r, height: 2 * r))
            cg.setFillColor(NSColor(srgbRed: 0.5, green: 0.9, blue: 0.72, alpha: 0.22 * (1 - p)).cgColor)
            cg.fillEllipse(in: CGRect(x: c.x! - r, y: c.y! - r, width: 2 * r, height: 2 * r))
        }
        if let at = position(t) {
            let pressed = clicks.contains { t >= $0.t - 0.02 && t < $0.t + 0.12 }
            let k: CGFloat = pressed ? 0.86 : 1.0
            let size = NSSize(width: arrow.size.width * 1.6 * k, height: arrow.size.height * 1.6 * k)
            arrow.draw(in: NSRect(x: at.x - hot.x * 1.6 * k, y: at.y - hot.y * 1.6 * k, width: size.width, height: size.height),
                       from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
        }
        NSGraphicsContext.restoreGraphicsState()
        CVPixelBufferUnlockBaseAddress(buffer, [])
        adaptor.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(n), timescale: CMTimeScale(fps)))
    }
    input.markAsFinished()
    let done = DispatchSemaphore(value: 0)
    writer.finishWriting { done.signal() }
    done.wait()
}

switch args.dropFirst().first {
case "record":
    guard args.count == 5, let id = UInt32(args[2]), let seconds = Double(args[3]) else { fail("record WINDOW_ID SECONDS OUT.mov") }
    record(windowID: id, seconds: seconds, out: URL(fileURLWithPath: args[4]))
case "still":
    guard args.count == 4, let id = UInt32(args[2]) else { fail("still WINDOW_ID OUT.png") }
    still(windowID: id, out: URL(fileURLWithPath: args[3]))
case "text":
    guard args.count == 7, let points = Double(args[3]) else { fail("text OUT.png POINTS WEIGHT HEX TEXT") }
    text(out: URL(fileURLWithPath: args[2]), points: CGFloat(points), weight: args[4], hex: args[5], string: args[6])
case "overlay":
    guard args.count == 4, let data = FileManager.default.contents(atPath: args[2]),
          let spec = try? JSONDecoder().decode(Spec.self, from: data) else { fail("overlay EVENTS.json OUT.mov") }
    overlay(spec: spec, out: URL(fileURLWithPath: args[3]))
default:
    fail("promo-kit record|still|text|overlay …")
}
