import Foundation
import ImageIO
import UniformTypeIdentifiers

// Photos from the gallery and images from the clipboard, made ready to attach: JPEG, or PNG for a PNG (screenshots
// keep sharp text and transparency), with the long side at most 2048 px. Files picked from Files are sent as they are.

/// The longest side an attached photo keeps.
public let attachImageMaxSide = 2048
/// JPEG quality for attached photos.
public let attachImageQuality = 0.85

public struct PreparedImage: Sendable, Equatable {
    public var data: Data
    /// `jpg` or `png`.
    public var ext: String
    public var width: Int
    public var height: Int
}

/// The image in `data` (any format ImageIO reads: HEIC, JPEG, PNG, GIF, TIFF, …) as an attachment, or nil when it
/// isn't one. A PNG that already fits is kept byte for byte; anything else is drawn again upright (so camera
/// metadata such as the location is not sent), scaled down to fit and encoded as JPEG, or PNG for a PNG.
public func prepareImage(_ data: Data, maxSide: Int = attachImageMaxSide, quality: Double = attachImageQuality) -> PreparedImage? {
    guard let src = CGImageSourceCreateWithData(data as CFData, nil), CGImageSourceGetCount(src) > 0,
        let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any],
        let w = props[kCGImagePropertyPixelWidth] as? Int, let h = props[kCGImagePropertyPixelHeight] as? Int, w > 0, h > 0
    else { return nil }
    let isPNG = (CGImageSourceGetType(src) as String?) == UTType.png.identifier
    let orientation = props[kCGImagePropertyOrientation] as? Int ?? 1
    if isPNG && max(w, h) <= maxSide && orientation == 1 { return PreparedImage(data: data, ext: "png", width: w, height: h) }
    let opts: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: min(maxSide, max(w, h)), kCGImageSourceShouldCacheImmediately: true,
    ]
    guard let img = CGImageSourceCreateThumbnailAtIndex(src, 0, opts as CFDictionary) else { return nil }
    let out = NSMutableData()
    let type = isPNG ? UTType.png : UTType.jpeg
    guard let dst = CGImageDestinationCreateWithData(out, type.identifier as CFString, 1, nil) else { return nil }
    let dprops: [CFString: Any] = isPNG ? [:] : [kCGImageDestinationLossyCompressionQuality: quality]
    CGImageDestinationAddImage(dst, img, dprops as CFDictionary)
    guard CGImageDestinationFinalize(dst) else { return nil }
    return PreparedImage(data: out as Data, ext: isPNG ? "png" : "jpg", width: img.width, height: img.height)
}

/// A small upright picture of an image file for its chip; nil when the file isn't an image.
public func imageThumbnail(_ url: URL, maxSide: Int) -> CGImage? {
    guard let src = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
    let opts: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceThumbnailMaxPixelSize: maxSide,
    ]
    return CGImageSourceCreateThumbnailAtIndex(src, 0, opts as CFDictionary)
}
