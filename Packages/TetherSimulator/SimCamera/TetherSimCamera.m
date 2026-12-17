// A camera for apps in the iOS Simulator, fed by Tether.
//
// The simulator has no camera: AVFoundation finds no capture device, so an app's camera screen
// stays black or says there is no camera. Tether launches the app with this library inserted
// (DYLD_INSERT_LIBRARIES) and TETHER_CAMERA_FEED naming a frame file it keeps writing (see
// TetherCameraFeed.h). The library supplies the shared or per-position pictures and an optional
// microphone to the public AVFoundation calls an app makes:
//
//   - finding a camera: AVCaptureDevice.default(...), DiscoverySession, deviceWithUniqueID:
//   - permission: authorizationStatusForMediaType: says authorized, requestAccess says yes
//   - AVCaptureDeviceInput for a camera or microphone, added to an AVCaptureSession
//   - AVCaptureAudioDataOutput: signed 16-bit mono PCM at 48 kHz from a looping sound file
//   - AVCaptureVideoDataOutput: sample buffers at 30 frames a second, in BGRA or 420v/420f
//   - AVCapturePhotoOutput: a photo of the current frame (JPEG data, CGImage, pixel buffer)
//   - AVCaptureMovieFileOutput: a video-only H.264 recording
//   - AVCaptureMetadataOutput: accepted (so setting code types does not throw), never reports
//   - AVCaptureVideoPreviewLayer: shows the frames with configurable horizontal mirroring
//
// The session, outputs and preview layer stay the app's real AVFoundation objects; the library
// keeps its own list of what was added to a session and does the delivering itself, because a
// real session refuses an input without real hardware behind it. The camera, its input, format
// and connection, and a captured photo are subclasses that answer from this file instead of
// AVFoundation's private state.
//
// Without TETHER_CAMERA_FEED the library changes nothing. It is loaded only into apps Tether
// launches with the camera on; system apps such as Camera never see it.

#import <Accelerate/Accelerate.h>
#import <AVFoundation/AVFoundation.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <ImageIO/ImageIO.h>
#import <QuartzCore/QuartzCore.h>
#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <dlfcn.h>
#import <objc/message.h>
#import <objc/runtime.h>
#import <os/log.h>
#import <stdatomic.h>
#import <sys/stat.h>

#import "TetherCameraFeed.h"

static os_log_t TSCLog(void) {
    static os_log_t log;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ log = os_log_create("dev.tether.simcamera", "camera"); });
    return log;
}

/// The frame rate frames are delivered at, whatever the source's own rate.
static const int32_t TSCFramesPerSecond = 30;
/// The size frames have before the first one arrives: portrait 1080p.
static const uint32_t TSCDefaultWidth = 1080;
static const uint32_t TSCDefaultHeight = 1920;

// MARK: - Runtime helpers

/// Replaces `selector` on `cls` with `block` and returns the implementation it had (possibly
/// inherited). An inherited method is added to `cls` instead of changed, so the superclass and
/// its other subclasses keep theirs.
static IMP TSCHook(Class cls, SEL selector, id block) {
    Method method = class_getInstanceMethod(cls, selector);
    if (!method) {
        os_log_error(TSCLog(), "no %{public}s on %{public}s", sel_getName(selector), class_getName(cls));
        return NULL;
    }
    IMP original = method_getImplementation(method);
    IMP replacement = imp_implementationWithBlock(block);
    if (!class_addMethod(cls, selector, replacement, method_getTypeEncoding(method))) {
        method_setImplementation(method, replacement);
    }
    return original;
}

static IMP TSCHookClass(Class cls, SEL selector, id block) {
    return TSCHook(object_getClass(cls), selector, block);
}

/// A zeroed instance of `cls`, made the way NSObject makes one. AVFoundation's own classes are
/// never initialised with their private initialisers; the subclasses below answer every call an
/// app makes from their own state.
static id TSCMake(Class cls) {
    typedef void *(*AllocFunction)(Class, SEL, NSZone *);
    AllocFunction alloc = (AllocFunction)method_getImplementation(class_getClassMethod([NSObject class], @selector(allocWithZone:)));
    return (__bridge_transfer id)alloc(cls, @selector(allocWithZone:), NULL);
}

/// Gives `cls` NSObject's dealloc, skipping its AVFoundation superclass's, which would release
/// private state these objects never had.
static void TSCUseRootDealloc(Class cls) {
    Method root = class_getInstanceMethod([NSObject class], NSSelectorFromString(@"dealloc"));
    class_addMethod(cls, NSSelectorFromString(@"dealloc"), method_getImplementation(root), method_getTypeEncoding(root));
}

// MARK: - Frames

/// One frame in every pixel format asked for so far. Immutable once made, so an app may keep
/// the buffers it was given.
@interface TSCFrame : NSObject
@property (nonatomic, readonly) uint64_t sequence;
@property (nonatomic, readonly) uint32_t width;
@property (nonatomic, readonly) uint32_t height;
@property (nonatomic, readonly) tcf_mirror_mode mirrorMode;
/// BGRA, backed by an IOSurface.
@property (nonatomic, readonly) CVPixelBufferRef bgra;
- (CVPixelBufferRef)pixelBufferInFormat:(OSType)format;
- (CGImageRef)image;
@end

/// Reads the feed file and keeps the newest frame.
@interface TSCFeed : NSObject
+ (instancetype)shared;
+ (instancetype)back;
+ (instancetype)front;
@property (nonatomic, readonly, copy) NSString *path;
/// Reads the file again; returns YES when the frame changed.
- (BOOL)refresh;
/// The newest frame: black until the first frame arrives and while the feed is stopped.
@property (atomic, readonly, strong) TSCFrame *frame;
@end

static CVPixelBufferRef TSCCreatePixelBuffer(uint32_t width, uint32_t height, OSType format) {
    NSDictionary *attributes = @{
        (id)kCVPixelBufferIOSurfacePropertiesKey: @{},
        (id)kCVPixelBufferMetalCompatibilityKey: @YES,
        (id)kCVPixelBufferCGImageCompatibilityKey: @YES,
        (id)kCVPixelBufferCGBitmapContextCompatibilityKey: @YES,
    };
    CVPixelBufferRef buffer = NULL;
    CVReturn status = CVPixelBufferCreate(kCFAllocatorDefault, width, height, format, (__bridge CFDictionaryRef)attributes, &buffer);
    if (status != kCVReturnSuccess) {
        os_log_error(TSCLog(), "CVPixelBufferCreate failed: %d", status);
        return NULL;
    }
    return buffer;
}

@implementation TSCFrame {
    CVPixelBufferRef _bgra;
    NSMutableDictionary<NSNumber *, id> *_converted;
    CGImageRef _image;
}

- (instancetype)initWithBGRA:(CVPixelBufferRef)bgra sequence:(uint64_t)sequence mirrorMode:(tcf_mirror_mode)mode {
    if ((self = [super init])) {
        _bgra = CVPixelBufferRetain(bgra);
        _sequence = sequence;
        _mirrorMode = mode;
        _width = (uint32_t)CVPixelBufferGetWidth(bgra);
        _height = (uint32_t)CVPixelBufferGetHeight(bgra);
        _converted = [NSMutableDictionary dictionary];
    }
    return self;
}

- (void)dealloc {
    CVPixelBufferRelease(_bgra);
    if (_image) CGImageRelease(_image);
}

- (CVPixelBufferRef)bgra {
    return _bgra;
}

/// The frame in `format`: BGRA as it is, 420v and 420f converted once with vImage.
- (CVPixelBufferRef)pixelBufferInFormat:(OSType)format {
    if (format == kCVPixelFormatType_32BGRA) return _bgra;
    if (format != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange && format != kCVPixelFormatType_420YpCbCr8BiPlanarFullRange) {
        return _bgra;
    }
    @synchronized (self) {
        id existing = _converted[@(format)];
        if (existing) return (__bridge CVPixelBufferRef)existing;
        CVPixelBufferRef yuv = TSCCreatePixelBuffer(_width, _height, format);
        if (!yuv) return _bgra;
        BOOL full = format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange;
        vImage_YpCbCrPixelRange range = full
            ? (vImage_YpCbCrPixelRange){0, 128, 255, 255, 255, 1, 255, 0}
            : (vImage_YpCbCrPixelRange){16, 128, 235, 240, 235, 16, 240, 16};
        vImage_ARGBToYpCbCr info;
        vImageConvert_ARGBToYpCbCr_GenerateConversion(kvImage_ARGBToYpCbCrMatrix_ITU_R_709_2, &range, &info,
            kvImageARGB8888, kvImage420Yp8_CbCr8, kvImageNoFlags);
        CVPixelBufferLockBaseAddress(_bgra, kCVPixelBufferLock_ReadOnly);
        CVPixelBufferLockBaseAddress(yuv, 0);
        vImage_Buffer source = {CVPixelBufferGetBaseAddress(_bgra), _height, _width, CVPixelBufferGetBytesPerRow(_bgra)};
        vImage_Buffer luma = {CVPixelBufferGetBaseAddressOfPlane(yuv, 0), _height, _width, CVPixelBufferGetBytesPerRowOfPlane(yuv, 0)};
        vImage_Buffer chroma = {CVPixelBufferGetBaseAddressOfPlane(yuv, 1), _height / 2, _width / 2, CVPixelBufferGetBytesPerRowOfPlane(yuv, 1)};
        // BGRA in memory is B, G, R, A; the converter reads A, R, G, B.
        const uint8_t permute[4] = {3, 2, 1, 0};
        vImageConvert_ARGB8888To420Yp8_CbCr8(&source, &luma, &chroma, &info, permute, kvImageNoFlags);
        CVPixelBufferUnlockBaseAddress(yuv, 0);
        CVPixelBufferUnlockBaseAddress(_bgra, kCVPixelBufferLock_ReadOnly);
        _converted[@(format)] = (__bridge_transfer id)yuv;
        return yuv;
    }
}

- (CGImageRef)image {
    @synchronized (self) {
        if (_image) return _image;
        CVPixelBufferLockBaseAddress(_bgra, kCVPixelBufferLock_ReadOnly);
        size_t bytesPerRow = CVPixelBufferGetBytesPerRow(_bgra);
        CFDataRef data = CFDataCreate(NULL, CVPixelBufferGetBaseAddress(_bgra), bytesPerRow * _height);
        CVPixelBufferUnlockBaseAddress(_bgra, kCVPixelBufferLock_ReadOnly);
        CGDataProviderRef provider = CGDataProviderCreateWithCFData(data);
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        _image = CGImageCreate(_width, _height, 8, 32, bytesPerRow, space,
            kCGBitmapByteOrder32Little | (CGBitmapInfo)kCGImageAlphaNoneSkipFirst, provider, NULL, false, kCGRenderingIntentDefault);
        CGColorSpaceRelease(space);
        CGDataProviderRelease(provider);
        CFRelease(data);
        return _image;
    }
}

@end

@implementation TSCFeed {
    tcf_reader *_reader;
    uint64_t _sequence;
    /// What the frame shows when there is no picture: 1 black for "no file or stopped".
    BOOL _showingBlank;
    TSCFrame *_frame;
}

+ (instancetype)shared {
    static TSCFeed *feed;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSString *path = NSProcessInfo.processInfo.environment[@"TETHER_CAMERA_FEED"];
        feed = [[TSCFeed alloc] initWithPath:path ?: @""];
        feed->_frame = [feed blankFrameWithWidth:TSCDefaultWidth height:TSCDefaultHeight mirrorMode:TCF_MIRROR_AUTO];
    });
    return feed;
}

+ (instancetype)back {
    static TSCFeed *feed;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        feed = [[TSCFeed alloc] initWithPath:[TSCFeed.shared.path.stringByDeletingLastPathComponent stringByAppendingPathComponent:@TCF_BACK_FILE]];
    });
    return feed;
}

+ (instancetype)front {
    static TSCFeed *feed;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        feed = [[TSCFeed alloc] initWithPath:[TSCFeed.shared.path.stringByDeletingLastPathComponent stringByAppendingPathComponent:@TCF_FRONT_FILE]];
    });
    return feed;
}

- (instancetype)initWithPath:(NSString *)path {
    if ((self = [super init])) {
        _path = [path copy];
        _reader = tcf_reader_create(path.fileSystemRepresentation);
        _showingBlank = YES;
    }
    return self;
}

- (TSCFrame *)frame {
    @synchronized (self) {
        // An inactive per-position feed follows the original shared camera.
        if (_frame || self == TSCFeed.shared) return _frame;
        return TSCFeed.shared.frame;
    }
}

- (TSCFrame *)blankFrameWithWidth:(uint32_t)width height:(uint32_t)height mirrorMode:(tcf_mirror_mode)mode {
    CVPixelBufferRef buffer = TSCCreatePixelBuffer(width, height, kCVPixelFormatType_32BGRA);
    if (!buffer) return nil;
    CVPixelBufferLockBaseAddress(buffer, 0);
    uint8_t *base = CVPixelBufferGetBaseAddress(buffer);
    size_t bytesPerRow = CVPixelBufferGetBytesPerRow(buffer);
    for (uint32_t row = 0; row < height; row++) {
        uint32_t *pixel = (uint32_t *)(base + row * bytesPerRow);
        for (uint32_t column = 0; column < width; column++) pixel[column] = 0xFF000000u;  // opaque black
    }
    CVPixelBufferUnlockBaseAddress(buffer, 0);
    TSCFrame *frame = [[TSCFrame alloc] initWithBGRA:buffer sequence:0 mirrorMode:mode];
    CVPixelBufferRelease(buffer);
    return frame;
}

- (BOOL)refresh {
    if (!_reader) return NO;
    tcf_frame read;
    tcf_read_result result = tcf_reader_read(_reader, &_sequence, &read);
    if (result == TCF_READ_NEW) {
        CVPixelBufferRef buffer = TSCCreatePixelBuffer(read.width, read.height, kCVPixelFormatType_32BGRA);
        if (!buffer) return NO;
        CVPixelBufferLockBaseAddress(buffer, 0);
        uint8_t *base = CVPixelBufferGetBaseAddress(buffer);
        size_t bytesPerRow = CVPixelBufferGetBytesPerRow(buffer);
        size_t rowBytes = (size_t)read.width * 4;
        for (uint32_t row = 0; row < read.height; row++) {
            memcpy(base + row * bytesPerRow, read.pixels + (size_t)row * read.bytes_per_row, rowBytes);
        }
        CVPixelBufferUnlockBaseAddress(buffer, 0);
        TSCFrame *frame = [[TSCFrame alloc] initWithBGRA:buffer sequence:read.sequence mirrorMode:read.mirror_mode];
        CVPixelBufferRelease(buffer);
        @synchronized (self) {
            _frame = frame;
            _showingBlank = NO;
        }
        return YES;
    }
    if (result == TCF_READ_NONE || result == TCF_READ_STOPPED || result == TCF_READ_INVALID) {
        if (self != TSCFeed.shared) {
            if (_showingBlank) return NO;
            @synchronized (self) {
                _frame = nil;
                _showingBlank = YES;
            }
            _sequence = 0;
            return YES;
        }
        tcf_mirror_mode mode = result == TCF_READ_STOPPED ? read.mirror_mode : TCF_MIRROR_AUTO;
        TSCFrame *current = self.frame;
        if (_showingBlank && current.mirrorMode == mode) return NO;
        TSCFrame *blank = [self blankFrameWithWidth:current.width height:current.height mirrorMode:mode];
        if (!blank) return NO;
        @synchronized (self) {
            _frame = blank;
            _showingBlank = YES;
        }
        // A stopped feed that starts again repeats its sequence numbers from where it was, so
        // forget the last one to take the next frame as new.
        _sequence = 0;
        return YES;
    }
    return NO;
}

@end

// MARK: - The camera, as AVFoundation objects

@interface TSCFrameRateRange : AVFrameRateRange
@end

@implementation TSCFrameRateRange
- (Float64)minFrameRate { return 1; }
- (Float64)maxFrameRate { return TSCFramesPerSecond; }
- (CMTime)minFrameDuration { return CMTimeMake(1, TSCFramesPerSecond); }
- (CMTime)maxFrameDuration { return CMTimeMake(1, 1); }
@end

@interface TSCFormat : AVCaptureDeviceFormat
@end

@implementation TSCFormat {
    CMVideoFormatDescriptionRef _description;
    NSArray *_ranges;
}

+ (instancetype)make {
    TSCFormat *format = TSCMake(self);
    // A camera's formats are in the sensor's landscape orientation; the frames an app receives
    // are portrait, as if the app had turned them upright already.
    CMVideoFormatDescriptionCreate(kCFAllocatorDefault, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
        (int32_t)TSCDefaultHeight, (int32_t)TSCDefaultWidth, NULL, &format->_description);
    format->_ranges = @[TSCMake([TSCFrameRateRange class])];
    return format;
}

- (NSString *)mediaType { return AVMediaTypeVideo; }
- (CMFormatDescriptionRef)formatDescription { return _description; }
- (NSArray<AVFrameRateRange *> *)videoSupportedFrameRateRanges { return _ranges; }
- (float)videoFieldOfView { return 70; }
- (BOOL)isVideoBinned { return NO; }
- (BOOL)isVideoStabilizationModeSupported:(AVCaptureVideoStabilizationMode)mode { return mode == AVCaptureVideoStabilizationModeOff; }
- (BOOL)isVideoStabilizationSupported { return NO; }
- (CGFloat)videoMaxZoomFactor { return 10; }
- (CGFloat)videoZoomFactorUpscaleThreshold { return 1; }
- (float)minISO { return 50; }
- (float)maxISO { return 1600; }
- (CMTime)minExposureDuration { return CMTimeMake(1, 8000); }
- (CMTime)maxExposureDuration { return CMTimeMake(1, 3); }
- (BOOL)isVideoHDRSupported { return NO; }
- (CMVideoDimensions)highResolutionStillImageDimensions { return (CMVideoDimensions){(int32_t)TSCDefaultHeight, (int32_t)TSCDefaultWidth}; }
- (NSArray<NSValue *> *)supportedMaxPhotoDimensions {
    CMVideoDimensions dimensions = {(int32_t)TSCDefaultHeight, (int32_t)TSCDefaultWidth};
    return @[[NSValue valueWithBytes:&dimensions objCType:@encode(CMVideoDimensions)]];
}
- (NSArray<NSNumber *> *)supportedColorSpaces { return @[@(AVCaptureColorSpace_sRGB)]; }
- (BOOL)isHighestPhotoQualitySupported { return YES; }
- (AVCaptureAutoFocusSystem)autoFocusSystem { return AVCaptureAutoFocusSystemContrastDetection; }
- (BOOL)isMultiCamSupported { return NO; }
- (BOOL)isCenterStageSupported { return NO; }
- (BOOL)isPortraitEffectSupported { return NO; }
- (NSArray *)supportedDepthDataFormats { return @[]; }
- (NSArray *)unsupportedCaptureOutputClasses { return @[]; }
- (NSArray *)secondaryNativeResolutionZoomFactors { return @[]; }
- (NSArray *)supportedVideoZoomFactorsForDepthDataDelivery { return @[]; }
// AVFoundation's own objects ask a format for the capture server's description of it, which
// this one does not have; nil is what they get on a simulator with no camera.
- (id)figCaptureSourceVideoFormat { return nil; }
- (NSString *)description { return [NSString stringWithFormat:@"<Tether camera format %u×%u, %d fps>", TSCDefaultHeight, TSCDefaultWidth, TSCFramesPerSecond]; }
@end

/// A built-in wide-angle camera, back or front.
@interface TSCCamera : AVCaptureDevice
@end

@implementation TSCCamera {
    AVCaptureDevicePosition _position;
    TSCFormat *_format;
    CMTime _minFrameDuration;
    CMTime _maxFrameDuration;
    AVCaptureFocusMode _focusMode;
    AVCaptureExposureMode _exposureMode;
    AVCaptureWhiteBalanceMode _whiteBalanceMode;
    CGPoint _focusPoint;
    CGPoint _exposurePoint;
    CGFloat _zoom;
    BOOL _subjectAreaMonitoring;
    BOOL _lowLightBoost;
    AVCaptureColorSpace _colorSpace;
}

+ (instancetype)cameraAt:(AVCaptureDevicePosition)position {
    TSCCamera *camera = TSCMake(self);
    camera->_position = position;
    camera->_format = [TSCFormat make];
    camera->_minFrameDuration = CMTimeMake(1, TSCFramesPerSecond);
    camera->_maxFrameDuration = CMTimeMake(1, TSCFramesPerSecond);
    camera->_focusMode = AVCaptureFocusModeContinuousAutoFocus;
    camera->_exposureMode = AVCaptureExposureModeContinuousAutoExposure;
    camera->_whiteBalanceMode = AVCaptureWhiteBalanceModeContinuousAutoWhiteBalance;
    camera->_focusPoint = CGPointMake(0.5, 0.5);
    camera->_exposurePoint = CGPointMake(0.5, 0.5);
    camera->_zoom = 1;
    return camera;
}

+ (NSArray<TSCCamera *> *)all {
    static NSArray *cameras;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        cameras = @[[TSCCamera cameraAt:AVCaptureDevicePositionBack], [TSCCamera cameraAt:AVCaptureDevicePositionFront]];
    });
    return cameras;
}

+ (TSCCamera *)back { return self.all[0]; }

/// The cameras that match a discovery request; nil arguments match anything.
+ (NSArray<TSCCamera *> *)matchingTypes:(NSArray<AVCaptureDeviceType> *)types mediaType:(AVMediaType)mediaType position:(AVCaptureDevicePosition)position {
    if (mediaType && ![mediaType isEqualToString:AVMediaTypeVideo]) return @[];
    if (types && ![types containsObject:AVCaptureDeviceTypeBuiltInWideAngleCamera]) return @[];
    NSMutableArray *found = [NSMutableArray array];
    for (TSCCamera *camera in self.all) {
        if (position == AVCaptureDevicePositionUnspecified || camera.position == position) [found addObject:camera];
    }
    return found;
}

- (NSString *)uniqueID { return _position == AVCaptureDevicePositionFront ? @"dev.tether.simcamera.front" : @"dev.tether.simcamera.back"; }
- (NSString *)modelID { return @"Tether Simulator Camera"; }
- (NSString *)localizedName { return _position == AVCaptureDevicePositionFront ? @"Front Camera" : @"Back Camera"; }
- (NSString *)manufacturer { return @"Tether"; }
- (AVCaptureDeviceType)deviceType { return AVCaptureDeviceTypeBuiltInWideAngleCamera; }
- (AVCaptureDevicePosition)position { return _position; }
- (BOOL)isConnected { return YES; }
- (BOOL)isSuspended { return NO; }
- (BOOL)isVirtualDevice { return NO; }
- (NSArray *)constituentDevices { return @[]; }
- (BOOL)hasMediaType:(AVMediaType)mediaType { return [mediaType isEqualToString:AVMediaTypeVideo]; }
- (BOOL)supportsAVCaptureSessionPreset:(AVCaptureSessionPreset)preset { return YES; }
- (NSArray<AVCaptureDeviceFormat *> *)formats { return @[_format]; }
- (AVCaptureDeviceFormat *)activeFormat { return _format; }
- (void)setActiveFormat:(AVCaptureDeviceFormat *)activeFormat {}
- (BOOL)lockForConfiguration:(NSError **)outError { return YES; }
- (void)unlockForConfiguration {}
- (CMTime)activeVideoMinFrameDuration { return _minFrameDuration; }
- (void)setActiveVideoMinFrameDuration:(CMTime)duration { _minFrameDuration = duration; }
- (CMTime)activeVideoMaxFrameDuration { return _maxFrameDuration; }
- (void)setActiveVideoMaxFrameDuration:(CMTime)duration { _maxFrameDuration = duration; }
- (BOOL)hasFlash { return NO; }
- (BOOL)isFlashAvailable { return NO; }
- (BOOL)hasTorch { return NO; }
- (BOOL)isTorchAvailable { return NO; }
- (BOOL)isTorchActive { return NO; }
- (float)torchLevel { return 0; }
- (BOOL)isTorchModeSupported:(AVCaptureTorchMode)mode { return mode == AVCaptureTorchModeOff; }
- (AVCaptureTorchMode)torchMode { return AVCaptureTorchModeOff; }
- (void)setTorchMode:(AVCaptureTorchMode)mode {}
- (BOOL)isFlashModeSupported:(AVCaptureFlashMode)mode { return mode == AVCaptureFlashModeOff; }
- (BOOL)isFocusModeSupported:(AVCaptureFocusMode)mode { return YES; }
- (AVCaptureFocusMode)focusMode { return _focusMode; }
- (void)setFocusMode:(AVCaptureFocusMode)mode { _focusMode = mode; }
- (BOOL)isFocusPointOfInterestSupported { return YES; }
- (CGPoint)focusPointOfInterest { return _focusPoint; }
- (void)setFocusPointOfInterest:(CGPoint)point { _focusPoint = point; }
- (BOOL)isAdjustingFocus { return NO; }
- (BOOL)isSmoothAutoFocusSupported { return NO; }
- (BOOL)isLockingFocusWithCustomLensPositionSupported { return NO; }
- (float)lensPosition { return 0.5f; }
- (AVCaptureAutoFocusRangeRestriction)autoFocusRangeRestriction { return AVCaptureAutoFocusRangeRestrictionNone; }
- (BOOL)isAutoFocusRangeRestrictionSupported { return NO; }
- (BOOL)isExposureModeSupported:(AVCaptureExposureMode)mode { return YES; }
- (AVCaptureExposureMode)exposureMode { return _exposureMode; }
- (void)setExposureMode:(AVCaptureExposureMode)mode { _exposureMode = mode; }
- (BOOL)isExposurePointOfInterestSupported { return YES; }
- (CGPoint)exposurePointOfInterest { return _exposurePoint; }
- (void)setExposurePointOfInterest:(CGPoint)point { _exposurePoint = point; }
- (BOOL)isAdjustingExposure { return NO; }
- (float)exposureTargetBias { return 0; }
- (float)minExposureTargetBias { return -8; }
- (float)maxExposureTargetBias { return 8; }
- (void)setExposureTargetBias:(float)bias completionHandler:(void (^)(CMTime))handler {
    if (handler) dispatch_async(dispatch_get_main_queue(), ^{ handler(CMClockGetTime(CMClockGetHostTimeClock())); });
}
- (float)ISO { return 100; }
- (CMTime)exposureDuration { return CMTimeMake(1, 60); }
- (BOOL)isWhiteBalanceModeSupported:(AVCaptureWhiteBalanceMode)mode { return YES; }
- (AVCaptureWhiteBalanceMode)whiteBalanceMode { return _whiteBalanceMode; }
- (void)setWhiteBalanceMode:(AVCaptureWhiteBalanceMode)mode { _whiteBalanceMode = mode; }
- (BOOL)isAdjustingWhiteBalance { return NO; }
- (CGFloat)videoZoomFactor { return _zoom; }
- (void)setVideoZoomFactor:(CGFloat)zoom { _zoom = MAX(1, MIN(10, zoom)); }
- (CGFloat)minAvailableVideoZoomFactor { return 1; }
- (CGFloat)maxAvailableVideoZoomFactor { return 10; }
- (void)rampToVideoZoomFactor:(CGFloat)factor withRate:(float)rate { self.videoZoomFactor = factor; }
- (void)cancelVideoZoomRamp {}
- (BOOL)isRampingVideoZoom { return NO; }
- (CGFloat)displayVideoZoomFactorMultiplier { return 1; }
- (NSArray *)virtualDeviceSwitchOverVideoZoomFactors { return @[]; }
- (BOOL)isSubjectAreaChangeMonitoringEnabled { return _subjectAreaMonitoring; }
- (void)setSubjectAreaChangeMonitoringEnabled:(BOOL)enabled { _subjectAreaMonitoring = enabled; }
- (BOOL)isLowLightBoostSupported { return NO; }
- (BOOL)isLowLightBoostEnabled { return NO; }
- (BOOL)automaticallyEnablesLowLightBoostWhenAvailable { return _lowLightBoost; }
- (void)setAutomaticallyEnablesLowLightBoostWhenAvailable:(BOOL)enabled { _lowLightBoost = enabled; }
- (BOOL)automaticallyAdjustsVideoHDREnabled { return NO; }
- (void)setAutomaticallyAdjustsVideoHDREnabled:(BOOL)enabled {}
- (BOOL)isVideoHDREnabled { return NO; }
- (void)setVideoHDREnabled:(BOOL)enabled {}
- (AVCaptureColorSpace)activeColorSpace { return _colorSpace; }
- (void)setActiveColorSpace:(AVCaptureColorSpace)space { _colorSpace = space; }
- (AVCaptureDeviceFormat *)activeDepthDataFormat { return nil; }
- (void)setActiveDepthDataFormat:(AVCaptureDeviceFormat *)format {}
- (BOOL)isGeometricDistortionCorrectionSupported { return NO; }
- (BOOL)isCenterStageActive { return NO; }
- (BOOL)isPortraitEffectActive { return NO; }
- (AVCaptureSystemPressureState *)systemPressureState { return nil; }
- (NSString *)description { return [NSString stringWithFormat:@"<Tether simulator camera: %@>", self.localizedName]; }
@end

/// A file-backed microphone becomes available when a file is first supplied. Keep existing
/// inputs alive after a stop, providing silence until the next file arrives.
static NSString *TSCMicrophonePath(void) {
    static NSString *path;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSString *camera = NSProcessInfo.processInfo.environment[@"TETHER_CAMERA_FEED"];
        path = [camera.stringByDeletingLastPathComponent stringByAppendingPathComponent:@TCF_MICROPHONE_FILE];
    });
    return path;
}

static BOOL TSCMicrophoneEnabled(void) {
    static atomic_bool enabled;
    if (!atomic_load(&enabled) && [NSFileManager.defaultManager fileExistsAtPath:TSCMicrophonePath()]) {
        atomic_store(&enabled, true);
    }
    return atomic_load(&enabled);
}

static CMAudioFormatDescriptionRef TSCMicrophoneFormat(void) {
    static CMAudioFormatDescriptionRef format;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        AudioStreamBasicDescription pcm = {
            .mSampleRate = TCF_AUDIO_SAMPLE_RATE,
            .mFormatID = kAudioFormatLinearPCM,
            .mFormatFlags = kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
            .mBytesPerPacket = 2, .mFramesPerPacket = 1, .mBytesPerFrame = 2,
            .mChannelsPerFrame = 1, .mBitsPerChannel = 16,
        };
        CMAudioFormatDescriptionCreate(kCFAllocatorDefault, &pcm, 0, NULL, 0, NULL, NULL, &format);
    });
    return format;
}

@interface TSCMicrophoneFormatDescription : AVCaptureDeviceFormat
@end

@implementation TSCMicrophoneFormatDescription
- (NSString *)mediaType { return AVMediaTypeAudio; }
- (CMFormatDescriptionRef)formatDescription { return TSCMicrophoneFormat(); }
- (NSArray *)videoSupportedFrameRateRanges { return @[]; }
- (NSString *)description { return @"<Tether microphone format, 48 kHz mono PCM>"; }
@end

@interface TSCMicrophone : AVCaptureDevice
@end

@implementation TSCMicrophone
+ (instancetype)shared {
    static TSCMicrophone *device;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ device = TSCMake(self); });
    return device;
}
- (NSString *)uniqueID { return @"dev.tether.simcamera.microphone"; }
- (NSString *)modelID { return @"Tether Simulator Microphone"; }
- (NSString *)localizedName { return @"Microphone"; }
- (NSString *)manufacturer { return @"Tether"; }
- (AVCaptureDeviceType)deviceType { return AVCaptureDeviceTypeMicrophone; }
- (AVCaptureDevicePosition)position { return AVCaptureDevicePositionUnspecified; }
- (BOOL)isConnected { return YES; }
- (BOOL)isSuspended { return NO; }
- (BOOL)isVirtualDevice { return NO; }
- (NSArray *)constituentDevices { return @[]; }
- (BOOL)hasMediaType:(AVMediaType)mediaType { return [mediaType isEqualToString:AVMediaTypeAudio]; }
- (BOOL)supportsAVCaptureSessionPreset:(AVCaptureSessionPreset)preset { return YES; }
- (AVCaptureDeviceFormat *)activeFormat {
    static TSCMicrophoneFormatDescription *format;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ format = TSCMake([TSCMicrophoneFormatDescription class]); });
    return format;
}
- (NSArray *)formats { return @[self.activeFormat]; }
- (void)setActiveFormat:(AVCaptureDeviceFormat *)format {}
- (BOOL)lockForConfiguration:(NSError **)outError { return YES; }
- (void)unlockForConfiguration {}
- (NSString *)description { return @"<Tether simulator microphone>"; }
@end

/// An AVCaptureDeviceInput for a simulated device. An instance is the app's own allocation
/// with its class changed, so it has no ivars; the device hangs off it as an associated object.
@interface TSCInput : AVCaptureDeviceInput
@end

static const void *TSCInputDeviceKey = &TSCInputDeviceKey;

@implementation TSCInput
- (AVCaptureDevice *)device { return objc_getAssociatedObject(self, TSCInputDeviceKey); }
- (NSArray<AVCaptureInputPort *> *)ports { return @[]; }
- (BOOL)unifiedAutoExposureDefaultsEnabled { return NO; }
- (void)setUnifiedAutoExposureDefaultsEnabled:(BOOL)enabled {}
- (CMTime)videoMinFrameDurationOverride { return kCMTimeInvalid; }
- (void)setVideoMinFrameDurationOverride:(CMTime)duration {}
- (NSString *)description { return [NSString stringWithFormat:@"<Tether camera input: %@>", self.device.localizedName]; }
@end

/// The connection between the camera and an output or preview layer.
static TSCFrame *TSCFrameForSession(AVCaptureSession *session);
static BOOL TSCPreviewIsMirrored(AVCaptureSession *session, tcf_mirror_mode mode);

@interface TSCConnection : AVCaptureConnection
@property (nonatomic, weak) AVCaptureOutput *tscOutput;
@property (nonatomic, weak) AVCaptureVideoPreviewLayer *tscLayer;
@end

@implementation TSCConnection {
    BOOL _disabled;
    NSInteger _orientation; // Backing storage for apps using the legacy orientation accessors.
    CGFloat _rotation;
    BOOL _mirrored;
    BOOL _adjustsMirroring;
    AVCaptureVideoStabilizationMode _stabilization;
}

+ (instancetype)make {
    TSCConnection *connection = TSCMake(self);
    connection->_orientation = 1; // Portrait in the legacy AVCaptureVideoOrientation ABI.
    connection->_rotation = 90;
    connection->_adjustsMirroring = YES;
    return connection;
}

- (AVCaptureOutput *)output { return self.tscOutput; }
- (AVCaptureVideoPreviewLayer *)videoPreviewLayer { return self.tscLayer; }
- (NSArray<AVCaptureInputPort *> *)inputPorts { return @[]; }
- (BOOL)isEnabled { return !_disabled; }
- (void)setEnabled:(BOOL)enabled { _disabled = !enabled; }
- (BOOL)isActive { return YES; }
- (NSArray *)audioChannels { return @[]; }
- (BOOL)isVideoOrientationSupported { return YES; }
- (AVCaptureVideoOrientation)videoOrientation { return _orientation; }
- (void)setVideoOrientation:(AVCaptureVideoOrientation)orientation { _orientation = orientation; }
- (BOOL)isVideoRotationAngleSupported:(CGFloat)angle { return YES; }
- (CGFloat)videoRotationAngle { return _rotation; }
- (void)setVideoRotationAngle:(CGFloat)angle { _rotation = angle; }
- (BOOL)isVideoMirroringSupported { return YES; }
- (BOOL)isVideoMirrored {
    AVCaptureVideoPreviewLayer *layer = self.tscLayer;
    return layer ? TSCPreviewIsMirrored(layer.session, TSCFrameForSession(layer.session).mirrorMode) : _mirrored;
}
- (void)setVideoMirrored:(BOOL)mirrored { _mirrored = mirrored; }
- (BOOL)automaticallyAdjustsVideoMirroring { return _adjustsMirroring; }
- (void)setAutomaticallyAdjustsVideoMirroring:(BOOL)adjusts { _adjustsMirroring = adjusts; }
- (BOOL)isVideoStabilizationSupported { return NO; }
- (AVCaptureVideoStabilizationMode)preferredVideoStabilizationMode { return _stabilization; }
- (void)setPreferredVideoStabilizationMode:(AVCaptureVideoStabilizationMode)mode { _stabilization = mode; }
- (AVCaptureVideoStabilizationMode)activeVideoStabilizationMode { return AVCaptureVideoStabilizationModeOff; }
- (BOOL)isVideoStabilizationEnabled { return NO; }
- (BOOL)isCameraIntrinsicMatrixDeliverySupported { return NO; }
- (BOOL)isCameraIntrinsicMatrixDeliveryEnabled { return NO; }
- (void)setCameraIntrinsicMatrixDeliveryEnabled:(BOOL)enabled {}
- (BOOL)isVideoMinFrameDurationSupported { return NO; }
- (BOOL)isVideoMaxFrameDurationSupported { return NO; }
- (CMTime)videoMinFrameDuration { return CMTimeMake(1, TSCFramesPerSecond); }
- (void)setVideoMinFrameDuration:(CMTime)duration {}
- (CMTime)videoMaxFrameDuration { return CMTimeMake(1, TSCFramesPerSecond); }
- (void)setVideoMaxFrameDuration:(CMTime)duration {}
- (CGFloat)videoMaxScaleAndCropFactor { return 1; }
- (CGFloat)videoScaleAndCropFactor { return 1; }
- (void)setVideoScaleAndCropFactor:(CGFloat)factor {}
- (NSString *)description { return @"<Tether camera connection>"; }
@end

@interface TSCResolvedPhotoSettings : AVCaptureResolvedPhotoSettings
@end

@implementation TSCResolvedPhotoSettings {
    int64_t _uniqueID;
    CMVideoDimensions _dimensions;
}

+ (instancetype)forSettings:(AVCapturePhotoSettings *)settings dimensions:(CMVideoDimensions)dimensions {
    TSCResolvedPhotoSettings *resolved = TSCMake(self);
    resolved->_uniqueID = settings.uniqueID;
    resolved->_dimensions = dimensions;
    return resolved;
}

- (int64_t)uniqueID { return _uniqueID; }
- (CMVideoDimensions)photoDimensions { return _dimensions; }
- (CMVideoDimensions)rawPhotoDimensions { return (CMVideoDimensions){0, 0}; }
- (CMVideoDimensions)previewDimensions { return (CMVideoDimensions){0, 0}; }
- (CMVideoDimensions)embeddedThumbnailDimensions { return (CMVideoDimensions){0, 0}; }
- (CMVideoDimensions)rawEmbeddedThumbnailDimensions { return (CMVideoDimensions){0, 0}; }
- (CMVideoDimensions)portraitEffectsMatteDimensions { return (CMVideoDimensions){0, 0}; }
- (CMVideoDimensions)livePhotoMovieDimensions { return (CMVideoDimensions){0, 0}; }
- (CMVideoDimensions)deferredPhotoProxyDimensions { return (CMVideoDimensions){0, 0}; }
- (BOOL)isFlashEnabled { return NO; }
- (BOOL)isRedEyeReductionEnabled { return NO; }
- (BOOL)isStillImageStabilizationEnabled { return NO; }
- (BOOL)isVirtualDeviceFusionEnabled { return NO; }
- (BOOL)isDualCameraFusionEnabled { return NO; }
- (BOOL)isContentAwareDistortionCorrectionEnabled { return NO; }
- (BOOL)isFastCapturePrioritizationEnabled { return NO; }
- (NSUInteger)expectedPhotoCount { return 1; }
- (CMTimeRange)photoProcessingTimeRange { return kCMTimeRangeZero; }
- (NSString *)description { return [NSString stringWithFormat:@"<Tether resolved photo settings %lld>", _uniqueID]; }
@end

@interface TSCPhoto : AVCapturePhoto
@end

@implementation TSCPhoto {
    TSCFrame *_frame;
    TSCResolvedPhotoSettings *_resolved;
    CMTime _timestamp;
    BOOL _wantsPixelBuffer;
    OSType _pixelFormat;
    NSData *_jpeg;
}

+ (instancetype)photoOf:(TSCFrame *)frame resolved:(TSCResolvedPhotoSettings *)resolved settings:(AVCapturePhotoSettings *)settings {
    TSCPhoto *photo = TSCMake(self);
    photo->_frame = frame;
    photo->_resolved = resolved;
    photo->_timestamp = CMClockGetTime(CMClockGetHostTimeClock());
    NSNumber *format = settings.format[(id)kCVPixelBufferPixelFormatTypeKey];
    photo->_wantsPixelBuffer = format != nil;
    photo->_pixelFormat = format ? (OSType)format.unsignedIntValue : kCVPixelFormatType_32BGRA;
    return photo;
}

- (CMTime)timestamp { return _timestamp; }
- (BOOL)isRawPhoto { return NO; }
- (CVPixelBufferRef)pixelBuffer { return _wantsPixelBuffer ? [_frame pixelBufferInFormat:_pixelFormat] : NULL; }
- (CVPixelBufferRef)previewPixelBuffer { return NULL; }
- (NSDictionary *)embeddedThumbnailPhotoFormat { return nil; }
- (AVDepthData *)depthData { return nil; }
- (AVPortraitEffectsMatte *)portraitEffectsMatte { return nil; }
- (AVCameraCalibrationData *)cameraCalibrationData { return nil; }
- (NSDictionary<NSString *, id> *)metadata {
    return @{(id)kCGImagePropertyOrientation: @1, (id)kCGImagePropertyPixelWidth: @(_frame.width), (id)kCGImagePropertyPixelHeight: @(_frame.height)};
}
- (AVCaptureResolvedPhotoSettings *)resolvedSettings { return _resolved; }
- (NSInteger)photoCount { return 1; }
- (AVCaptureDeviceType)sourceDeviceType { return AVCaptureDeviceTypeBuiltInWideAngleCamera; }
- (AVCaptureBracketedStillImageSettings *)bracketSettings { return nil; }
- (NSInteger)sequenceCount { return 1; }
- (AVCaptureLensStabilizationStatus)lensStabilizationStatus { return AVCaptureLensStabilizationStatusUnsupported; }
- (CGImageRef)CGImageRepresentation { return _frame.image; }
- (CGImageRef)previewCGImageRepresentation { return _frame.image; }
- (NSData *)fileDataRepresentation {
    @synchronized (self) {
        if (_jpeg) return _jpeg;
        NSMutableData *data = [NSMutableData data];
        CGImageDestinationRef destination = CGImageDestinationCreateWithData((__bridge CFMutableDataRef)data, (__bridge CFStringRef)UTTypeJPEG.identifier, 1, NULL);
        if (!destination) return nil;
        CGImageDestinationAddImage(destination, _frame.image, (__bridge CFDictionaryRef)@{(id)kCGImageDestinationLossyCompressionQuality: @0.9});
        BOOL done = CGImageDestinationFinalize(destination);
        CFRelease(destination);
        _jpeg = done ? data : nil;
        return _jpeg;
    }
}
- (NSData *)fileDataRepresentationWithCustomizer:(id)customizer { return self.fileDataRepresentation; }
- (NSData *)fileDataRepresentationWithReplacementMetadata:(NSDictionary *)metadata replacementEmbeddedThumbnailPhotoFormat:(NSDictionary *)format replacementEmbeddedThumbnailPixelBuffer:(CVPixelBufferRef)buffer replacementDepthData:(AVDepthData *)depth {
    return self.fileDataRepresentation;
}
- (NSString *)description { return [NSString stringWithFormat:@"<Tether photo %u×%u>", _frame.width, _frame.height]; }
@end

// MARK: - What the app added to its sessions

@class TSCMovieRecording;
static void TSCFinishMovies(NSArray<AVCaptureOutput *> *outputs, AVCaptureSession *session);

/// The simulated camera and microphone inputs and the outputs the library serves.
@interface TSCSessionState : NSObject
@property (nonatomic, strong) NSMutableArray<TSCInput *> *inputs;
@property (nonatomic, strong) NSMutableArray<AVCaptureOutput *> *outputs;
@property (nonatomic) BOOL running;
@property (nonatomic, copy) AVCaptureSessionPreset preset;
@end

@implementation TSCSessionState
- (instancetype)init {
    if ((self = [super init])) {
        _inputs = [NSMutableArray array];
        _outputs = [NSMutableArray array];
    }
    return self;
}

- (void)dealloc {
    TSCFinishMovies(_outputs, nil);
}
@end

/// What the library keeps for one output it serves.
@interface TSCOutputState : NSObject
@property (nonatomic, weak) AVCaptureSession *session;
@property (nonatomic, strong) TSCConnection *connection;
@property (nonatomic, copy) NSDictionary<NSString *, id> *videoSettings;
@property (nonatomic, copy) NSArray<AVMetadataObjectType> *metadataTypes;
/// Set while the app's delegate has a frame it has not returned from.
@property (atomic) BOOL busy;
@property (nonatomic) CMVideoDimensions maxPhotoDimensions;
/// Recording and its final metrics are accessed under TSCLock.
@property (nonatomic, strong) TSCMovieRecording *recording;
@property (nonatomic) CMTime recordedDuration;
@property (nonatomic) int64_t recordedFileSize;
@end

@implementation TSCOutputState
@end

static const void *TSCSessionKey = &TSCSessionKey;
static const void *TSCOutputKey = &TSCOutputKey;
static const void *TSCLayerConnectionKey = &TSCLayerConnectionKey;
static const void *TSCLayerFramesKey = &TSCLayerFramesKey;
static const void *TSCDiscoveryKey = &TSCDiscoveryKey;

/// Every lock-protected list: the sessions that are running with a camera, and the preview
/// layers the app made.
static NSObject *TSCLock(void) {
    static NSObject *lock;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ lock = [NSObject new]; });
    return lock;
}

static NSHashTable<AVCaptureSession *> *TSCRunningSessions(void) {
    static NSHashTable *table;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ table = [NSHashTable weakObjectsHashTable]; });
    return table;
}

static NSHashTable<AVCaptureVideoPreviewLayer *> *TSCPreviewLayers(void) {
    static NSHashTable *table;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ table = [NSHashTable weakObjectsHashTable]; });
    return table;
}

static TSCSessionState *TSCStateOfSession(AVCaptureSession *session, BOOL create) {
    @synchronized (TSCLock()) {
        TSCSessionState *state = objc_getAssociatedObject(session, TSCSessionKey);
        if (!state && create) {
            state = [TSCSessionState new];
            objc_setAssociatedObject(session, TSCSessionKey, state, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        }
        return state;
    }
}

static TSCOutputState *TSCStateOfOutput(AVCaptureOutput *output) {
    return objc_getAssociatedObject(output, TSCOutputKey);
}

/// The outputs the library serves itself rather than handing to the real session.
static BOOL TSCServes(AVCaptureOutput *output) {
    return [output isKindOfClass:[AVCaptureVideoDataOutput class]]
        || [output isKindOfClass:[AVCapturePhotoOutput class]]
        || [output isKindOfClass:[AVCaptureMovieFileOutput class]]
        || [output isKindOfClass:[AVCaptureMetadataOutput class]]
        || ([output isKindOfClass:[AVCaptureAudioDataOutput class]] && TSCMicrophoneEnabled());
}

static AVCaptureDevice *TSCDeviceForSession(AVCaptureSession *session, AVMediaType type) {
    @synchronized (TSCLock()) {
        for (TSCInput *input in TSCStateOfSession(session, NO).inputs) {
            if ([input.device hasMediaType:type]) return input.device;
        }
        return nil;
    }
}

static BOOL TSCSessionHasCamera(AVCaptureSession *session) {
    return TSCDeviceForSession(session, AVMediaTypeVideo) != nil;
}

static BOOL TSCHasInputForOutput(AVCaptureSession *session, AVCaptureOutput *output) {
    return [output isKindOfClass:[AVCaptureAudioDataOutput class]]
        ? TSCDeviceForSession(session, AVMediaTypeAudio) != nil : TSCSessionHasCamera(session);
}

static TSCFrame *TSCFrameForSession(AVCaptureSession *session) {
    AVCaptureDevice *camera = TSCDeviceForSession(session, AVMediaTypeVideo);
    return camera.position == AVCaptureDevicePositionFront ? TSCFeed.front.frame : TSCFeed.back.frame;
}

static BOOL TSCPreviewIsMirrored(AVCaptureSession *session, tcf_mirror_mode mode) {
    if (mode != TCF_MIRROR_AUTO) return mode == TCF_MIRROR_ON;
    return TSCDeviceForSession(session, AVMediaTypeVideo).position == AVCaptureDevicePositionFront;
}

static void TSCStartPump(void);
static void TSCUpdatePreviews(void);

// MARK: - Delivering frames

static dispatch_queue_t TSCPumpQueue(void) {
    static dispatch_queue_t queue;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        queue = dispatch_queue_create("dev.tether.simcamera.frames", dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0));
    });
    return queue;
}

static CMSampleBufferRef TSCCreateSampleBuffer(CVPixelBufferRef pixels, CMTime time) {
    CMVideoFormatDescriptionRef format = NULL;
    if (CMVideoFormatDescriptionCreateForImageBuffer(kCFAllocatorDefault, pixels, &format) != noErr) return NULL;
    CMSampleTimingInfo timing = {CMTimeMake(1, TSCFramesPerSecond), time, kCMTimeInvalid};
    CMSampleBufferRef sample = NULL;
    CMSampleBufferCreateReadyWithImageBuffer(kCFAllocatorDefault, pixels, format, &timing, &sample);
    CFRelease(format);
    return sample;
}

// MARK: - Movies

static dispatch_queue_t TSCMovieDelegateQueue(void) {
    static dispatch_queue_t queue;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ queue = dispatch_queue_create("dev.tether.simcamera.movie.delegate", DISPATCH_QUEUE_SERIAL); });
    return queue;
}

static NSError *TSCMovieError(AVError code, NSString *description) {
    return [NSError errorWithDomain:AVFoundationErrorDomain code:code userInfo:@{NSLocalizedDescriptionKey: description}];
}

/// The writer runs off the frame pump. The session lock orders frame submissions and stop
/// requests. The pump drops frames while the writer is handling a previous frame.
@interface TSCMovieRecording : NSObject
@property (nonatomic, readonly, copy) NSURL *url;
@property (nonatomic, readonly) BOOL acceptingFrames;
@property (nonatomic, readonly) CMTime duration;
@property (nonatomic, readonly) int64_t fileSize;
- (instancetype)initWithOutput:(AVCaptureMovieFileOutput *)output
                           URL:(NSURL *)url
                      delegate:(id<AVCaptureFileOutputRecordingDelegate>)delegate
                    connection:(TSCConnection *)connection;
- (void)deliver:(TSCFrame *)frame time:(CMTime)time;
- (void)stop;
@end

@implementation TSCMovieRecording {
    AVCaptureMovieFileOutput *_output;
    id<AVCaptureFileOutputRecordingDelegate> _delegate;
    NSArray<AVCaptureConnection *> *_connections;
    dispatch_queue_t _queue;
    atomic_bool _busy;
    AVAssetWriter *_writer;
    AVAssetWriterInput *_input;
    CMTime _firstTime;
    CMTime _duration;
    uint32_t _width;
    uint32_t _height;
    BOOL _finishing;
}

- (instancetype)initWithOutput:(AVCaptureMovieFileOutput *)output
                           URL:(NSURL *)url
                      delegate:(id<AVCaptureFileOutputRecordingDelegate>)delegate
                    connection:(TSCConnection *)connection {
    if ((self = [super init])) {
        _output = output;
        _url = [url copy];
        _delegate = delegate;
        _connections = @[connection];
        _queue = dispatch_queue_create("dev.tether.simcamera.movie.writer", DISPATCH_QUEUE_SERIAL);
        atomic_init(&_busy, false);
        _acceptingFrames = YES;
        _duration = kCMTimeZero;
    }
    return self;
}

- (CMTime)duration {
    @synchronized (self) { return _duration; }
}

- (int64_t)fileSize {
    struct stat info;
    return CMTimeCompare(self.duration, kCMTimeZero) > 0 && stat(_url.fileSystemRepresentation, &info) == 0 ? info.st_size : 0;
}

- (void)completeWithError:(NSError *)error {
    int64_t size = self.fileSize;
    @synchronized (TSCLock()) {
        _acceptingFrames = NO;
        TSCOutputState *state = TSCStateOfOutput(_output);
        state.recordedFileSize = size;
        state.recordedDuration = self.duration;
        state.recording = nil;
        dispatch_async(TSCMovieDelegateQueue(), ^{
            if ([self->_delegate respondsToSelector:@selector(captureOutput:didFinishRecordingToOutputFileAtURL:fromConnections:error:)]) {
                [self->_delegate captureOutput:self->_output didFinishRecordingToOutputFileAtURL:self->_url
                    fromConnections:self->_connections error:error];
            }
        });
    }
}

- (void)failWithError:(NSError *)error {
    _finishing = YES;
    if (_writer.status == AVAssetWriterStatusWriting) [_writer cancelWriting];
    [self completeWithError:error];
}

- (NSError *)openWriterForFrame:(TSCFrame *)frame atTime:(CMTime)time {
    AVFileType type = [_url.pathExtension.lowercaseString isEqualToString:@"mp4"] ? AVFileTypeMPEG4 : AVFileTypeQuickTimeMovie;
    NSError *error = nil;
    _writer = [[AVAssetWriter alloc] initWithURL:_url fileType:type error:&error];
    if (!_writer) return error ?: TSCMovieError(AVErrorUnknown, @"The movie file could not be opened.");
    _writer.movieFragmentInterval = CMTimeMake(1, 1);
    _width = frame.width;
    _height = frame.height;
    NSDictionary *settings = @{
        AVVideoCodecKey: AVVideoCodecTypeH264,
        AVVideoWidthKey: @(_width),
        AVVideoHeightKey: @(_height),
    };
    if (![_writer canApplyOutputSettings:settings forMediaType:AVMediaTypeVideo]) {
        return TSCMovieError(AVErrorUnknown, @"The movie encoder does not support the camera frame size.");
    }
    _input = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo outputSettings:settings];
    _input.expectsMediaDataInRealTime = YES;
    if (![_writer canAddInput:_input]) {
        return TSCMovieError(AVErrorUnknown, @"The movie file could not accept a video track.");
    }
    [_writer addInput:_input];
    if (![_writer startWriting]) return _writer.error ?: TSCMovieError(AVErrorUnknown, @"The movie encoder could not start.");
    [_writer startSessionAtSourceTime:time];
    _firstTime = time;
    return nil;
}

/// The first frame sets the movie size. The feed can change size if a session starts on a
/// blank frame and then starts reading an iPad's feed file.
- (CMSampleBufferRef)newSampleForFrame:(TSCFrame *)frame time:(CMTime)time CF_RETURNS_RETAINED {
    if (frame.width == _width && frame.height == _height) return TSCCreateSampleBuffer(frame.bgra, time);
    CVPixelBufferRef resized = TSCCreatePixelBuffer(_width, _height, kCVPixelFormatType_32BGRA);
    if (!resized) return NULL;
    CVPixelBufferLockBaseAddress(frame.bgra, kCVPixelBufferLock_ReadOnly);
    CVPixelBufferLockBaseAddress(resized, 0);
    vImage_Buffer source = {CVPixelBufferGetBaseAddress(frame.bgra), frame.height, frame.width, CVPixelBufferGetBytesPerRow(frame.bgra)};
    vImage_Buffer destination = {CVPixelBufferGetBaseAddress(resized), _height, _width, CVPixelBufferGetBytesPerRow(resized)};
    vImage_Error status = vImageScale_ARGB8888(&source, &destination, NULL, kvImageNoFlags);
    CVPixelBufferUnlockBaseAddress(resized, 0);
    CVPixelBufferUnlockBaseAddress(frame.bgra, kCVPixelBufferLock_ReadOnly);
    CMSampleBufferRef sample = status == kvImageNoError ? TSCCreateSampleBuffer(resized, time) : NULL;
    CVPixelBufferRelease(resized);
    return sample;
}

- (void)append:(TSCFrame *)frame time:(CMTime)time {
    if (_finishing) return;
    NSError *error = _writer ? _writer.error : [self openWriterForFrame:frame atTime:time];
    if (error) {
        [self failWithError:error];
        return;
    }
    if (!_input.readyForMoreMediaData) return;
    CMSampleBufferRef sample = [self newSampleForFrame:frame time:time];
    if (!sample) return;
    BOOL appended = [_input appendSampleBuffer:sample];
    CFRelease(sample);
    if (!appended) {
        if (_writer.error) [self failWithError:_writer.error];
        return;
    }
    BOOL first;
    @synchronized (self) {
        first = CMTimeCompare(_duration, kCMTimeZero) == 0;
        _duration = CMTimeAdd(CMTimeSubtract(time, _firstTime), CMTimeMake(1, TSCFramesPerSecond));
    }
    if (first) {
        dispatch_async(TSCMovieDelegateQueue(), ^{
            if ([self->_delegate respondsToSelector:@selector(captureOutput:didStartRecordingToOutputFileAtURL:fromConnections:)]) {
                [self->_delegate captureOutput:self->_output didStartRecordingToOutputFileAtURL:self->_url fromConnections:self->_connections];
            }
        });
    }
}

- (void)deliver:(TSCFrame *)frame time:(CMTime)time {
    if (!_acceptingFrames || atomic_exchange(&_busy, true)) return;
    dispatch_async(_queue, ^{
        [self append:frame time:time];
        atomic_store(&self->_busy, false);
    });
}

- (void)stop {
    if (!_acceptingFrames) return;
    _acceptingFrames = NO;
    dispatch_async(_queue, ^{
        if (self->_finishing) return;
        if (CMTimeCompare(self.duration, kCMTimeZero) == 0 || self->_writer.status != AVAssetWriterStatusWriting) {
            [self failWithError:self->_writer.error ?: TSCMovieError(AVErrorNoDataCaptured, @"The movie captured no camera frames.")];
            return;
        }
        self->_finishing = YES;
        [self->_input markAsFinished];
        [self->_writer finishWritingWithCompletionHandler:^{
            NSError *error = self->_writer.status == AVAssetWriterStatusCompleted ? nil :
                self->_writer.error ?: TSCMovieError(AVErrorUnknown, @"The movie file could not be finished.");
            [self completeWithError:error];
        }];
    });
}

@end

static void TSCFinishMovies(NSArray<AVCaptureOutput *> *outputs, AVCaptureSession *session) {
    @synchronized (TSCLock()) {
        for (AVCaptureOutput *output in outputs) {
            TSCOutputState *state = TSCStateOfOutput(output);
            if (state.session == session) [state.recording stop];
        }
    }
}

// MARK: - Frame pump

static OSType TSCPixelFormatOf(TSCOutputState *state) {
    NSNumber *format = state.videoSettings[(id)kCVPixelBufferPixelFormatTypeKey];
    // A real camera's default is 4:2:0 video range.
    return format ? (OSType)format.unsignedIntValue : kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
}

/// One audio block per frame tick, shared by all the app's microphone outputs. Use a sample
/// clock so the small timing differences between timer firings do not introduce gaps.
static CMSampleBufferRef TSCCreateAudioSample(CMTime now) {
    static tcf_reader *reader;
    static CMTime next;
    if (!reader) reader = tcf_reader_create(TSCMicrophonePath().fileSystemRepresentation);
    const int count = TCF_AUDIO_SAMPLE_RATE / TSCFramesPerSecond;
    const size_t bytes = count * sizeof(int16_t);
    CMTime duration = CMTimeMake(count, TCF_AUDIO_SAMPLE_RATE);
    if (!CMTIME_IS_VALID(next) || fabs(CMTimeGetSeconds(CMTimeSubtract(now, next))) > 0.1) next = now;
    CMTime time = next;
    next = CMTimeAdd(next, duration);
    int16_t *pcm = malloc(bytes);
    if (!pcm) return NULL;
    tcf_reader_read_audio(reader, pcm, count);
    CMBlockBufferRef buffer = NULL;
    if (CMBlockBufferCreateWithMemoryBlock(kCFAllocatorDefault, pcm, bytes, kCFAllocatorMalloc,
            NULL, 0, bytes, 0, &buffer) != noErr) {
        free(pcm);
        return NULL;
    }
    CMSampleBufferRef sample = NULL;
    CMAudioSampleBufferCreateReadyWithPacketDescriptions(kCFAllocatorDefault, buffer, TSCMicrophoneFormat(),
        count, time, NULL, &sample);
    CFRelease(buffer);
    return sample;
}

/// Resolve the camera per session so simultaneous sessions can use different lenses.
static void TSCDeliver(NSArray<AVCaptureSession *> *sessions) {
    CMTime now = CMClockGetTime(CMClockGetHostTimeClock());
    CMSampleBufferRef audio = NULL;
    for (AVCaptureSession *session in sessions) {
        NSArray<AVCaptureOutput *> *outputs;
        TSCFrame *frame;
        BOOL hasMicrophone;
        @synchronized (TSCLock()) {
            outputs = [TSCStateOfSession(session, NO).outputs copy];
            frame = TSCSessionHasCamera(session) ? TSCFrameForSession(session) : nil;
            hasMicrophone = TSCDeviceForSession(session, AVMediaTypeAudio) != nil;
        }
        for (AVCaptureOutput *output in outputs) {
            TSCOutputState *state = TSCStateOfOutput(output);
            if (frame && [output isKindOfClass:[AVCaptureMovieFileOutput class]]) {
                @synchronized (TSCLock()) {
                    if (state.session == session && state.connection.isEnabled) [state.recording deliver:frame time:now];
                }
                continue;
            }
            id delegate;
            dispatch_queue_t queue;
            BOOL microphone = [output isKindOfClass:[AVCaptureAudioDataOutput class]];
            if (microphone && hasMicrophone) {
                AVCaptureAudioDataOutput *sound = (AVCaptureAudioDataOutput *)output;
                delegate = sound.sampleBufferDelegate;
                queue = sound.sampleBufferCallbackQueue;
            } else if (frame && [output isKindOfClass:[AVCaptureVideoDataOutput class]]) {
                AVCaptureVideoDataOutput *video = (AVCaptureVideoDataOutput *)output;
                delegate = video.sampleBufferDelegate;
                queue = video.sampleBufferCallbackQueue;
            } else {
                continue;
            }
            if (state.session != session || !delegate || !queue || !state.connection.isEnabled) continue;
            if (microphone && !audio) audio = TSCCreateAudioSample(now);
            // A slow delegate misses this block instead of building an unbounded callback queue.
            if (state.busy) continue;
            CMSampleBufferRef sample;
            if (microphone) {
                if (!audio) continue;
                sample = (CMSampleBufferRef)CFRetain(audio);
            } else {
                sample = TSCCreateSampleBuffer([frame pixelBufferInFormat:TSCPixelFormatOf(state)], now);
            }
            if (!sample) continue;
            state.busy = YES;
            TSCConnection *connection = state.connection;
            dispatch_async(queue, ^{
                if ([delegate respondsToSelector:@selector(captureOutput:didOutputSampleBuffer:fromConnection:)]) {
                    [delegate captureOutput:output didOutputSampleBuffer:sample fromConnection:connection];
                }
                CFRelease(sample);
                state.busy = NO;
            });
        }
    }
    if (audio) CFRelease(audio);
}

static dispatch_source_t TSCTimer;

static void TSCTick(void) {
    NSArray<AVCaptureSession *> *sessions;
    @synchronized (TSCLock()) { sessions = TSCRunningSessions().allObjects; }
    if (!sessions.count) {
        if (TSCTimer) {
            dispatch_source_cancel(TSCTimer);
            TSCTimer = nil;
        }
        TSCUpdatePreviews();
        return;
    }
    // Both producers keep playing on the Mac. Copy full-size frames into this app only
    // for the lenses it is currently using, and skip them in a microphone-only app.
    BOOL back = NO, front = NO;
    for (AVCaptureSession *session in sessions) {
        AVCaptureDevicePosition position = TSCDeviceForSession(session, AVMediaTypeVideo).position;
        if (position == AVCaptureDevicePositionBack) back = YES;
        if (position == AVCaptureDevicePositionFront) front = YES;
    }
    BOOL changed = (back || front) && [TSCFeed.shared refresh];
    if (back) changed |= [TSCFeed.back refresh];
    if (front) changed |= [TSCFeed.front refresh];
    TSCDeliver(sessions);
    if (changed) TSCUpdatePreviews();
}

/// Starts the 30-per-second timer when it is not running. Safe from any thread.
static void TSCStartPump(void) {
    dispatch_async(TSCPumpQueue(), ^{
        if (TSCTimer) return;
        TSCTimer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, TSCPumpQueue());
        dispatch_source_set_timer(TSCTimer, dispatch_time(DISPATCH_TIME_NOW, 0), NSEC_PER_SEC / TSCFramesPerSecond, NSEC_PER_MSEC);
        dispatch_source_set_event_handler(TSCTimer, ^{ TSCTick(); });
        dispatch_resume(TSCTimer);
    });
}

// MARK: - Preview layers

/// The sublayer of a preview layer that shows the frames.
static CALayer *TSCFramesLayerOf(AVCaptureVideoPreviewLayer *layer, BOOL create) {
    CALayer *frames = objc_getAssociatedObject(layer, TSCLayerFramesKey);
    if (!frames && create) {
        frames = [CALayer layer];
        frames.name = @"Tether camera frames";
        frames.masksToBounds = YES;
        objc_setAssociatedObject(layer, TSCLayerFramesKey, frames, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        // Beneath anything the app draws over its preview, such as a focus frame.
        [layer insertSublayer:frames atIndex:0];
    }
    return frames;
}

static CALayerContentsGravity TSCGravity(AVLayerVideoGravity gravity) {
    if ([gravity isEqualToString:AVLayerVideoGravityResizeAspectFill]) return kCAGravityResizeAspectFill;
    if ([gravity isEqualToString:AVLayerVideoGravityResize]) return kCAGravityResize;
    return kCAGravityResizeAspect;
}

static void TSCLayOut(AVCaptureVideoPreviewLayer *layer) {
    CALayer *frames = TSCFramesLayerOf(layer, NO);
    if (!frames) return;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    CGRect bounds = layer.bounds;
    frames.bounds = (CGRect){CGPointZero, bounds.size};
    frames.position = CGPointMake(CGRectGetMidX(bounds), CGRectGetMidY(bounds));
    frames.contentsGravity = TSCGravity(layer.videoGravity);
    [CATransaction commit];
}

/// Shows the newest frame in every preview layer whose session is running with a camera, and
/// nothing in the others.
static void TSCUpdatePreviews(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        NSArray<AVCaptureVideoPreviewLayer *> *layers;
        @synchronized (TSCLock()) { layers = TSCPreviewLayers().allObjects; }
        for (AVCaptureVideoPreviewLayer *layer in layers) {
            AVCaptureSession *session = layer.session;
            BOOL showing = session && TSCStateOfSession(session, NO).running && TSCSessionHasCamera(session);
            CALayer *frames = TSCFramesLayerOf(layer, showing);
            if (!frames) continue;
            [CATransaction begin];
            [CATransaction setDisableActions:YES];
            TSCFrame *frame = showing ? TSCFrameForSession(session) : nil;
            frames.contents = (__bridge id)frame.image;
            BOOL mirrored = showing && TSCPreviewIsMirrored(session, frame.mirrorMode);
            frames.affineTransform = mirrored ? CGAffineTransformMakeScale(-1, 1) : CGAffineTransformIdentity;
            [CATransaction commit];
            TSCLayOut(layer);
        }
    });
}

// MARK: - Photos

static dispatch_queue_t TSCPhotoQueue(void) {
    static dispatch_queue_t queue;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ queue = dispatch_queue_create("dev.tether.simcamera.photos", DISPATCH_QUEUE_SERIAL); });
    return queue;
}

/// Takes the current frame as a photo and tells the delegate in the order AVFoundation does.
static void TSCCapturePhoto(AVCapturePhotoOutput *output, AVCapturePhotoSettings *settings, id<AVCapturePhotoCaptureDelegate> delegate) {
    TSCFrame *frame = TSCFrameForSession(TSCStateOfOutput(output).session);
    CMVideoDimensions dimensions = {(int32_t)frame.width, (int32_t)frame.height};
    TSCResolvedPhotoSettings *resolved = [TSCResolvedPhotoSettings forSettings:settings dimensions:dimensions];
    dispatch_async(TSCPhotoQueue(), ^{
        if ([delegate respondsToSelector:@selector(captureOutput:willBeginCaptureForResolvedSettings:)]) {
            [delegate captureOutput:output willBeginCaptureForResolvedSettings:resolved];
        }
        if ([delegate respondsToSelector:@selector(captureOutput:willCapturePhotoForResolvedSettings:)]) {
            [delegate captureOutput:output willCapturePhotoForResolvedSettings:resolved];
        }
        if ([delegate respondsToSelector:@selector(captureOutput:didCapturePhotoForResolvedSettings:)]) {
            [delegate captureOutput:output didCapturePhotoForResolvedSettings:resolved];
        }
        if ([delegate respondsToSelector:@selector(captureOutput:didFinishProcessingPhoto:error:)]) {
            TSCPhoto *photo = [TSCPhoto photoOf:frame resolved:resolved settings:settings];
            [delegate captureOutput:output didFinishProcessingPhoto:photo error:nil];
        }
        if ([delegate respondsToSelector:@selector(captureOutput:didFinishCaptureForResolvedSettings:error:)]) {
            [delegate captureOutput:output didFinishCaptureForResolvedSettings:resolved error:nil];
        }
    });
}

// MARK: - Hooks

/// Original implementations, called for everything that is not the camera's.
static IMP original_sessionCanAddInput, original_sessionAddInput, original_sessionRemoveInput, original_sessionInputs;
static IMP original_sessionCanAddOutput, original_sessionAddOutput, original_sessionRemoveOutput, original_sessionOutputs;
static IMP original_sessionConnections, original_sessionStartRunning, original_sessionStopRunning, original_sessionIsRunning;
static IMP original_sessionCanSetPreset, original_sessionSetPreset, original_sessionPreset, original_sessionBegin, original_sessionCommit;
static IMP original_outputConnections, original_outputConnectionWithMediaType;
static IMP original_videoSettings, original_setVideoSettings, original_availablePixelFormats;
static IMP original_capturePhoto, original_photoCodecTypes, original_photoPixelFormats, original_setMaxPhotoDimensions, original_maxPhotoDimensions;
static IMP original_setHighResolution, original_setQualityPrioritization;
static IMP original_availableMetadataTypes, original_setMetadataTypes, original_metadataTypes;
static IMP original_layerLayout, original_layerConnection;
static IMP original_discoveryDevices, original_discoverySession;

/// How deep this thread is in a call to AVFoundation's own session methods. Inside them the
/// session's inputs, outputs and connections are only its real ones: AVFoundation reads private
/// state from what it finds there, which the camera's objects do not have.
static __thread int TSCOwnCalls;

/// The images AVFoundation's capture classes live in.
static const void *TSCCaptureImages[4];

static void TSCFindCaptureImages(void) {
    // Methods each class defines itself, looked up before any is hooked.
    Class classes[] = {[AVCaptureSession class], [AVCaptureVideoPreviewLayer class], [AVCaptureOutput class], [AVCaptureConnection class]};
    SEL selectors[] = {@selector(startRunning), @selector(setSession:), @selector(connectionWithMediaType:), @selector(mediaType)};
    for (int index = 0; index < 4; index++) {
        Dl_info info;
        Method method = class_getInstanceMethod(classes[index], selectors[index]);
        TSCCaptureImages[index] = method && dladdr((const void *)method_getImplementation(method), &info) ? info.dli_fbase : NULL;
    }
}

/// Whether the code at `address`, a hook's return address, is AVFoundation's. AVFoundation
/// asks its sessions and outputs for their inputs, outputs and connections from many places
/// (configuration, preview layers, hardware cost) and reads private state from each; it gets
/// only the real ones, while the app sees the camera's too.
static BOOL TSCCalledByAVFoundation(const void *address) {
    if (TSCOwnCalls) return YES;
    Dl_info info;
    if (!dladdr(address, &info)) return NO;
    for (int index = 0; index < 4; index++) {
        if (TSCCaptureImages[index] && info.dli_fbase == TSCCaptureImages[index]) return YES;
    }
    return NO;
}

static void TSCAsAVFoundation(void (^body)(void)) {
    TSCOwnCalls++;
    @try {
        body();
    } @finally {
        TSCOwnCalls--;
    }
}

static void TSCChangeRunning(AVCaptureSession *session, TSCSessionState *state, BOOL running) {
    if (state.running == running) return;
    [session willChangeValueForKey:@"running"];
    @synchronized (TSCLock()) {
        state.running = running;
        if (running) [TSCRunningSessions() addObject:session];
        else {
            [TSCRunningSessions() removeObject:session];
            TSCFinishMovies(state.outputs, session);
        }
    }
    [session didChangeValueForKey:@"running"];
    [NSNotificationCenter.defaultCenter postNotificationName:running ? AVCaptureSessionDidStartRunningNotification : AVCaptureSessionDidStopRunningNotification object:session];
    if (running) TSCStartPump();
    TSCUpdatePreviews();
}

/// Whether the real session holds anything of its own (such as a microphone), so that
/// starting and stopping it does something.
static BOOL TSCRealSessionHasContent(AVCaptureSession *session) {
    NSArray *inputs = ((NSArray *(*)(id, SEL))original_sessionInputs)(session, @selector(inputs));
    NSArray *outputs = ((NSArray *(*)(id, SEL))original_sessionOutputs)(session, @selector(outputs));
    return inputs.count > 0 || outputs.count > 0;
}

static void TSCHookSession(void) {
    Class cls = [AVCaptureSession class];

    original_sessionCanAddInput = TSCHook(cls, @selector(canAddInput:), ^BOOL(AVCaptureSession *session, AVCaptureInput *input) {
        if ([input isKindOfClass:[TSCInput class]]) {
            // Ordinary sessions have a single video route. A second lens needs its own session.
            AVMediaType type = [[(TSCInput *)input device] hasMediaType:AVMediaTypeAudio] ? AVMediaTypeAudio : AVMediaTypeVideo;
            return !TSCDeviceForSession(session, type);
        }
        return ((BOOL(*)(id, SEL, id))original_sessionCanAddInput)(session, @selector(canAddInput:), input);
    });
    original_sessionAddInput = TSCHook(cls, @selector(addInput:), ^(AVCaptureSession *session, AVCaptureInput *input) {
        if (![input isKindOfClass:[TSCInput class]]) {
            ((void(*)(id, SEL, id))original_sessionAddInput)(session, @selector(addInput:), input);
            return;
        }
        TSCSessionState *state = TSCStateOfSession(session, YES);
        [session willChangeValueForKey:@"inputs"];
        @synchronized (TSCLock()) {
            if (![state.inputs containsObject:(TSCInput *)input]) [state.inputs addObject:(TSCInput *)input];
        }
        [session didChangeValueForKey:@"inputs"];
        TSCUpdatePreviews();
    });
    original_sessionRemoveInput = TSCHook(cls, @selector(removeInput:), ^(AVCaptureSession *session, AVCaptureInput *input) {
        if (![input isKindOfClass:[TSCInput class]]) {
            ((void(*)(id, SEL, id))original_sessionRemoveInput)(session, @selector(removeInput:), input);
            return;
        }
        [session willChangeValueForKey:@"inputs"];
        @synchronized (TSCLock()) {
            TSCSessionState *state = TSCStateOfSession(session, NO);
            [state.inputs removeObject:(TSCInput *)input];
            if (!TSCSessionHasCamera(session)) TSCFinishMovies(state.outputs, session);
        }
        [session didChangeValueForKey:@"inputs"];
        TSCUpdatePreviews();
    });
    original_sessionInputs = TSCHook(cls, @selector(inputs), ^NSArray *(AVCaptureSession *session) {
        NSArray *real = ((NSArray *(*)(id, SEL))original_sessionInputs)(session, @selector(inputs));
        TSCSessionState *state = TSCStateOfSession(session, NO);
        if (!state || TSCCalledByAVFoundation(__builtin_return_address(0))) return real;
        @synchronized (TSCLock()) { return [real arrayByAddingObjectsFromArray:state.inputs]; }
    });

    original_sessionCanAddOutput = TSCHook(cls, @selector(canAddOutput:), ^BOOL(AVCaptureSession *session, AVCaptureOutput *output) {
        if (TSCServes(output)) {
            TSCOutputState *state = TSCStateOfOutput(output);
            return state == nil || state.session == nil;
        }
        return ((BOOL(*)(id, SEL, id))original_sessionCanAddOutput)(session, @selector(canAddOutput:), output);
    });
    original_sessionAddOutput = TSCHook(cls, @selector(addOutput:), ^(AVCaptureSession *session, AVCaptureOutput *output) {
        if (!TSCServes(output)) {
            ((void(*)(id, SEL, id))original_sessionAddOutput)(session, @selector(addOutput:), output);
            return;
        }
        TSCSessionState *state = TSCStateOfSession(session, YES);
        [session willChangeValueForKey:@"outputs"];
        @synchronized (TSCLock()) {
            TSCOutputState *outputState = TSCStateOfOutput(output);
            if (!outputState) {
                outputState = [TSCOutputState new];
                outputState.connection = [TSCConnection make];
                outputState.connection.tscOutput = output;
                objc_setAssociatedObject(output, TSCOutputKey, outputState, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            }
            if (!outputState.session) {
                outputState.session = session;
                [state.outputs addObject:output];
            }
        }
        [session didChangeValueForKey:@"outputs"];
    });
    original_sessionRemoveOutput = TSCHook(cls, @selector(removeOutput:), ^(AVCaptureSession *session, AVCaptureOutput *output) {
        if (!TSCServes(output)) {
            ((void(*)(id, SEL, id))original_sessionRemoveOutput)(session, @selector(removeOutput:), output);
            return;
        }
        [session willChangeValueForKey:@"outputs"];
        @synchronized (TSCLock()) {
            TSCOutputState *state = TSCStateOfOutput(output);
            if (state.session == session) {
                [state.recording stop];
                state.session = nil;
                [TSCStateOfSession(session, NO).outputs removeObject:output];
            }
        }
        [session didChangeValueForKey:@"outputs"];
    });
    original_sessionOutputs = TSCHook(cls, @selector(outputs), ^NSArray *(AVCaptureSession *session) {
        NSArray *real = ((NSArray *(*)(id, SEL))original_sessionOutputs)(session, @selector(outputs));
        TSCSessionState *state = TSCStateOfSession(session, NO);
        if (!state || TSCCalledByAVFoundation(__builtin_return_address(0))) return real;
        @synchronized (TSCLock()) { return [real arrayByAddingObjectsFromArray:state.outputs]; }
    });
    original_sessionConnections = TSCHook(cls, @selector(connections), ^NSArray *(AVCaptureSession *session) {
        NSArray *real = ((NSArray *(*)(id, SEL))original_sessionConnections)(session, @selector(connections));
        TSCSessionState *state = TSCStateOfSession(session, NO);
        if (!state.inputs.count || TSCCalledByAVFoundation(__builtin_return_address(0))) return real;
        NSMutableArray *all = [real mutableCopy];
        @synchronized (TSCLock()) {
            for (AVCaptureOutput *output in state.outputs) {
                TSCConnection *connection = TSCStateOfOutput(output).connection;
                if (connection && TSCHasInputForOutput(session, output)) [all addObject:connection];
            }
        }
        return all;
    });

    original_sessionStartRunning = TSCHook(cls, @selector(startRunning), ^(AVCaptureSession *session) {
        if (TSCRealSessionHasContent(session)) {
            TSCAsAVFoundation(^{ ((void(*)(id, SEL))original_sessionStartRunning)(session, @selector(startRunning)); });
        }
        TSCSessionState *state = TSCStateOfSession(session, NO);
        if (state.inputs.count) TSCChangeRunning(session, state, YES);
    });
    original_sessionStopRunning = TSCHook(cls, @selector(stopRunning), ^(AVCaptureSession *session) {
        if (TSCRealSessionHasContent(session)) {
            TSCAsAVFoundation(^{ ((void(*)(id, SEL))original_sessionStopRunning)(session, @selector(stopRunning)); });
        }
        TSCSessionState *state = TSCStateOfSession(session, NO);
        if (state) TSCChangeRunning(session, state, NO);
    });
    original_sessionIsRunning = TSCHook(cls, @selector(isRunning), ^BOOL(AVCaptureSession *session) {
        if (TSCStateOfSession(session, NO).running) return YES;
        return ((BOOL(*)(id, SEL))original_sessionIsRunning)(session, @selector(isRunning));
    });

    // A real session checks a preset against its inputs; with only the camera it has none.
    original_sessionCanSetPreset = TSCHook(cls, @selector(canSetSessionPreset:), ^BOOL(AVCaptureSession *session, AVCaptureSessionPreset preset) {
        if (TSCRealSessionHasContent(session)) {
            __block BOOL can = NO;
            TSCAsAVFoundation(^{ can = ((BOOL(*)(id, SEL, id))original_sessionCanSetPreset)(session, @selector(canSetSessionPreset:), preset); });
            return can;
        }
        return YES;
    });
    original_sessionSetPreset = TSCHook(cls, @selector(setSessionPreset:), ^(AVCaptureSession *session, AVCaptureSessionPreset preset) {
        TSCStateOfSession(session, YES).preset = preset;
        @try {
            TSCAsAVFoundation(^{ ((void(*)(id, SEL, id))original_sessionSetPreset)(session, @selector(setSessionPreset:), preset); });
        } @catch (NSException *exception) {
            os_log_debug(TSCLog(), "session refused preset %{public}@: %{public}@", preset, exception.reason);
        }
    });
    // Configuration changes are applied by AVFoundation, which walks the session's connections.
    original_sessionBegin = TSCHook(cls, @selector(beginConfiguration), ^(AVCaptureSession *session) {
        TSCAsAVFoundation(^{ ((void(*)(id, SEL))original_sessionBegin)(session, @selector(beginConfiguration)); });
    });
    original_sessionCommit = TSCHook(cls, @selector(commitConfiguration), ^(AVCaptureSession *session) {
        TSCAsAVFoundation(^{ ((void(*)(id, SEL))original_sessionCommit)(session, @selector(commitConfiguration)); });
    });
    original_sessionPreset = TSCHook(cls, @selector(sessionPreset), ^AVCaptureSessionPreset(AVCaptureSession *session) {
        AVCaptureSessionPreset preset = TSCStateOfSession(session, NO).preset;
        return preset ?: ((AVCaptureSessionPreset(*)(id, SEL))original_sessionPreset)(session, @selector(sessionPreset));
    });
}

static IMP original_movieStart, original_movieStop, original_movieRecording, original_movieURL;
static IMP original_movieDuration, original_movieSize;

static void TSCHookMovieOutput(void) {
    Class cls = [AVCaptureMovieFileOutput class];
    original_movieStart = TSCHook(cls, @selector(startRecordingToOutputFileURL:recordingDelegate:), ^(AVCaptureMovieFileOutput *output, NSURL *url, id<AVCaptureFileOutputRecordingDelegate> delegate) {
        TSCOutputState *state = TSCStateOfOutput(output);
        if (!state) {
            ((void(*)(id, SEL, id, id))original_movieStart)(output, @selector(startRecordingToOutputFileURL:recordingDelegate:), url, delegate);
            return;
        }
        @synchronized (TSCLock()) {
            if (state.recording) return;
            AVCaptureSession *session = state.session;
            NSError *error = nil;
            if (!url.isFileURL) {
                error = TSCMovieError(AVErrorUnknown, @"The movie output must be a file URL.");
            } else if (!TSCStateOfSession(session, NO).running || !TSCSessionHasCamera(session) || !state.connection.isEnabled) {
                error = TSCMovieError(AVErrorSessionNotRunning, @"The movie output has no running camera connection.");
            }
            if (error) {
                dispatch_async(TSCMovieDelegateQueue(), ^{
                    if ([delegate respondsToSelector:@selector(captureOutput:didFinishRecordingToOutputFileAtURL:fromConnections:error:)]) {
                        [delegate captureOutput:output didFinishRecordingToOutputFileAtURL:url fromConnections:@[] error:error];
                    }
                });
                return;
            }
            state.recording = [[TSCMovieRecording alloc] initWithOutput:output URL:url delegate:delegate connection:state.connection];
        }
    });
    original_movieStop = TSCHook(cls, @selector(stopRecording), ^(AVCaptureMovieFileOutput *output) {
        TSCOutputState *state = TSCStateOfOutput(output);
        if (!state) {
            ((void(*)(id, SEL))original_movieStop)(output, @selector(stopRecording));
            return;
        }
        @synchronized (TSCLock()) { [state.recording stop]; }
    });
    original_movieRecording = TSCHook(cls, @selector(isRecording), ^BOOL(AVCaptureMovieFileOutput *output) {
        TSCOutputState *state = TSCStateOfOutput(output);
        if (!state) return ((BOOL(*)(id, SEL))original_movieRecording)(output, @selector(isRecording));
        @synchronized (TSCLock()) { return state.recording.acceptingFrames; }
    });
    original_movieURL = TSCHook(cls, @selector(outputFileURL), ^NSURL *(AVCaptureMovieFileOutput *output) {
        TSCOutputState *state = TSCStateOfOutput(output);
        if (!state) return ((NSURL *(*)(id, SEL))original_movieURL)(output, @selector(outputFileURL));
        @synchronized (TSCLock()) { return state.recording.url; }
    });
    original_movieDuration = TSCHook(cls, @selector(recordedDuration), ^CMTime(AVCaptureMovieFileOutput *output) {
        TSCOutputState *state = TSCStateOfOutput(output);
        if (!state) return ((CMTime(*)(id, SEL))original_movieDuration)(output, @selector(recordedDuration));
        @synchronized (TSCLock()) {
            if (state.recording) return state.recording.duration;
            return CMTIME_IS_VALID(state.recordedDuration) ? state.recordedDuration : kCMTimeZero;
        }
    });
    original_movieSize = TSCHook(cls, @selector(recordedFileSize), ^int64_t(AVCaptureMovieFileOutput *output) {
        TSCOutputState *state = TSCStateOfOutput(output);
        if (!state) return ((int64_t(*)(id, SEL))original_movieSize)(output, @selector(recordedFileSize));
        TSCMovieRecording *recording;
        @synchronized (TSCLock()) {
            recording = state.recording;
            if (!recording) return state.recordedFileSize;
        }
        return recording.fileSize;
    });
}

static void TSCHookOutputs(void) {
    Class output = [AVCaptureOutput class];
    original_outputConnections = TSCHook(output, @selector(connections), ^NSArray *(AVCaptureOutput *self) {
        TSCOutputState *state = TSCStateOfOutput(self);
        if (state.session && !TSCCalledByAVFoundation(__builtin_return_address(0)) && TSCHasInputForOutput(state.session, self)) return @[state.connection];
        return ((NSArray *(*)(id, SEL))original_outputConnections)(self, @selector(connections));
    });
    original_outputConnectionWithMediaType = TSCHook(output, @selector(connectionWithMediaType:), ^AVCaptureConnection *(AVCaptureOutput *self, AVMediaType mediaType) {
        TSCOutputState *state = TSCStateOfOutput(self);
        if (state.session && !TSCCalledByAVFoundation(__builtin_return_address(0)) && TSCHasInputForOutput(state.session, self)) {
            if ([self isKindOfClass:[AVCaptureAudioDataOutput class]]) {
                return [mediaType isEqualToString:AVMediaTypeAudio] ? state.connection : nil;
            }
            return [mediaType isEqualToString:AVMediaTypeVideo] || [mediaType isEqualToString:AVMediaTypeMetadataObject] ? state.connection : nil;
        }
        return ((AVCaptureConnection *(*)(id, SEL, id))original_outputConnectionWithMediaType)(self, @selector(connectionWithMediaType:), mediaType);
    });

    Class video = [AVCaptureVideoDataOutput class];
    original_videoSettings = TSCHook(video, @selector(videoSettings), ^NSDictionary *(AVCaptureVideoDataOutput *self) {
        TSCOutputState *state = TSCStateOfOutput(self);
        if (state.videoSettings) return state.videoSettings;
        TSCFrame *frame = TSCFrameForSession(state.session);
        return @{(id)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange),
                 (id)kCVPixelBufferWidthKey: @(frame.width),
                 (id)kCVPixelBufferHeightKey: @(frame.height)};
    });
    original_setVideoSettings = TSCHook(video, @selector(setVideoSettings:), ^(AVCaptureVideoDataOutput *self, NSDictionary *settings) {
        TSCOutputState *state = TSCStateOfOutput(self);
        if (!state) {
            state = [TSCOutputState new];
            state.connection = [TSCConnection make];
            state.connection.tscOutput = self;
            objc_setAssociatedObject(self, TSCOutputKey, state, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        }
        state.videoSettings = settings;
        @try {
            ((void(*)(id, SEL, id))original_setVideoSettings)(self, @selector(setVideoSettings:), settings);
        } @catch (NSException *exception) {
            os_log_debug(TSCLog(), "video output refused settings: %{public}@", exception.reason);
        }
    });
    original_availablePixelFormats = TSCHook(video, @selector(availableVideoCVPixelFormatTypes), ^NSArray *(AVCaptureVideoDataOutput *self) {
        return @[@(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange), @(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange), @(kCVPixelFormatType_32BGRA)];
    });

    Class photo = [AVCapturePhotoOutput class];
    original_capturePhoto = TSCHook(photo, @selector(capturePhotoWithSettings:delegate:), ^(AVCapturePhotoOutput *self, AVCapturePhotoSettings *settings, id<AVCapturePhotoCaptureDelegate> delegate) {
        TSCOutputState *state = TSCStateOfOutput(self);
        if (!state.session) {
            ((void(*)(id, SEL, id, id))original_capturePhoto)(self, @selector(capturePhotoWithSettings:delegate:), settings, delegate);
            return;
        }
        if (!TSCStateOfSession(state.session, NO).running || !TSCSessionHasCamera(state.session)) {
            // AVFoundation's own message for a photo taken without a running session.
            [NSException raise:NSInvalidArgumentException format:@"*** -[AVCapturePhotoOutput capturePhotoWithSettings:delegate:] No active and enabled video connection"];
        }
        TSCCapturePhoto(self, settings, delegate);
    });
    original_photoCodecTypes = TSCHook(photo, @selector(availablePhotoCodecTypes), ^NSArray *(AVCapturePhotoOutput *self) {
        return @[AVVideoCodecTypeJPEG];
    });
    original_photoPixelFormats = TSCHook(photo, @selector(availablePhotoPixelFormatTypes), ^NSArray *(AVCapturePhotoOutput *self) {
        return @[@(kCVPixelFormatType_32BGRA), @(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange), @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange)];
    });
    original_setMaxPhotoDimensions = TSCHook(photo, @selector(setMaxPhotoDimensions:), ^(AVCapturePhotoOutput *self, CMVideoDimensions dimensions) {
        @try {
            ((void(*)(id, SEL, CMVideoDimensions))original_setMaxPhotoDimensions)(self, @selector(setMaxPhotoDimensions:), dimensions);
        } @catch (NSException *exception) {
            os_log_debug(TSCLog(), "photo output refused dimensions: %{public}@", exception.reason);
        }
    });
    original_maxPhotoDimensions = TSCHook(photo, @selector(maxPhotoDimensions), ^CMVideoDimensions(AVCapturePhotoOutput *self) {
        TSCFrame *frame = TSCFrameForSession(TSCStateOfOutput(self).session);
        return (CMVideoDimensions){(int32_t)frame.width, (int32_t)frame.height};
    });
    original_setHighResolution = TSCHook(photo, @selector(setHighResolutionCaptureEnabled:), ^(AVCapturePhotoOutput *self, BOOL enabled) {
        @try {
            ((void(*)(id, SEL, BOOL))original_setHighResolution)(self, @selector(setHighResolutionCaptureEnabled:), enabled);
        } @catch (NSException *exception) {
        }
    });
    original_setQualityPrioritization = TSCHook(photo, @selector(setMaxPhotoQualityPrioritization:), ^(AVCapturePhotoOutput *self, AVCapturePhotoQualityPrioritization value) {
        @try {
            ((void(*)(id, SEL, NSInteger))original_setQualityPrioritization)(self, @selector(setMaxPhotoQualityPrioritization:), value);
        } @catch (NSException *exception) {
        }
    });

    // Code scanning is not simulated, but an app that asks for QR codes must not crash.
    Class metadata = [AVCaptureMetadataOutput class];
    original_availableMetadataTypes = TSCHook(metadata, @selector(availableMetadataObjectTypes), ^NSArray *(AVCaptureMetadataOutput *self) {
        TSCOutputState *state = TSCStateOfOutput(self);
        if (state.session && TSCSessionHasCamera(state.session)) {
            return @[AVMetadataObjectTypeQRCode, AVMetadataObjectTypeEAN13Code, AVMetadataObjectTypeEAN8Code, AVMetadataObjectTypeCode128Code,
                AVMetadataObjectTypeCode39Code, AVMetadataObjectTypeUPCECode, AVMetadataObjectTypePDF417Code, AVMetadataObjectTypeAztecCode,
                AVMetadataObjectTypeDataMatrixCode, AVMetadataObjectTypeFace];
        }
        return ((NSArray *(*)(id, SEL))original_availableMetadataTypes)(self, @selector(availableMetadataObjectTypes));
    });
    original_setMetadataTypes = TSCHook(metadata, @selector(setMetadataObjectTypes:), ^(AVCaptureMetadataOutput *self, NSArray *types) {
        TSCOutputState *state = TSCStateOfOutput(self);
        if (state.session && TSCSessionHasCamera(state.session)) {
            state.metadataTypes = types;
            return;
        }
        ((void(*)(id, SEL, id))original_setMetadataTypes)(self, @selector(setMetadataObjectTypes:), types);
    });
    original_metadataTypes = TSCHook(metadata, @selector(metadataObjectTypes), ^NSArray *(AVCaptureMetadataOutput *self) {
        TSCOutputState *state = TSCStateOfOutput(self);
        if (state.metadataTypes) return state.metadataTypes;
        return ((NSArray *(*)(id, SEL))original_metadataTypes)(self, @selector(metadataObjectTypes));
    });
}

static void TSCHookPreviewLayer(void) {
    Class cls = [AVCaptureVideoPreviewLayer class];
    // Every preview layer is laid out once it is on screen, which is when it starts to matter.
    original_layerLayout = TSCHook(cls, @selector(layoutSublayers), ^(AVCaptureVideoPreviewLayer *layer) {
        ((void(*)(id, SEL))original_layerLayout)(layer, @selector(layoutSublayers));
        BOOL isNew;
        @synchronized (TSCLock()) {
            isNew = ![TSCPreviewLayers() containsObject:layer];
            if (isNew) [TSCPreviewLayers() addObject:layer];
        }
        if (isNew) TSCUpdatePreviews();
        TSCLayOut(layer);
    });
    original_layerConnection = TSCHook(cls, @selector(connection), ^AVCaptureConnection *(AVCaptureVideoPreviewLayer *layer) {
        AVCaptureSession *session = layer.session;
        if (session && TSCSessionHasCamera(session)) {
            TSCConnection *connection = objc_getAssociatedObject(layer, TSCLayerConnectionKey);
            if (!connection) {
                connection = [TSCConnection make];
                connection.tscLayer = layer;
                objc_setAssociatedObject(layer, TSCLayerConnectionKey, connection, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            }
            return connection;
        }
        return ((AVCaptureConnection *(*)(id, SEL))original_layerConnection)(layer, @selector(connection));
    });
}

/// The arguments a discovery session was made with.
@interface TSCDiscoveryRequest : NSObject
@property (nonatomic, copy) NSArray<AVCaptureDeviceType> *types;
@property (nonatomic, copy) AVMediaType mediaType;
@property (nonatomic) AVCaptureDevicePosition position;
@end

@implementation TSCDiscoveryRequest
@end

static NSArray<AVCaptureDevice *> *TSCMatchingDevices(NSArray *types, AVMediaType mediaType, AVCaptureDevicePosition position) {
    NSArray *found = [TSCCamera matchingTypes:types mediaType:mediaType position:position];
    if (position == AVCaptureDevicePositionUnspecified && (!mediaType || [mediaType isEqualToString:AVMediaTypeAudio])
            && (!types || [types containsObject:AVCaptureDeviceTypeMicrophone]) && TSCMicrophoneEnabled()) {
        return [found arrayByAddingObject:TSCMicrophone.shared];
    }
    return found;
}

static void TSCHookDiscovery(void) {
    Class device = [AVCaptureDevice class];
    TSCHookClass(device, @selector(defaultDeviceWithMediaType:), ^AVCaptureDevice *(Class cls, AVMediaType mediaType) {
        if ([mediaType isEqualToString:AVMediaTypeAudio] && TSCMicrophoneEnabled()) return TSCMicrophone.shared;
        return [mediaType isEqualToString:AVMediaTypeVideo] ? TSCCamera.back : nil;
    });
    TSCHookClass(device, @selector(defaultDeviceWithDeviceType:mediaType:position:), ^AVCaptureDevice *(Class cls, AVCaptureDeviceType type, AVMediaType mediaType, AVCaptureDevicePosition position) {
        return TSCMatchingDevices(type ? @[type] : nil, mediaType, position).firstObject;
    });
    TSCHookClass(device, @selector(deviceWithUniqueID:), ^AVCaptureDevice *(Class cls, NSString *uniqueID) {
        for (AVCaptureDevice *device in TSCMatchingDevices(nil, nil, AVCaptureDevicePositionUnspecified)) {
            if ([device.uniqueID isEqualToString:uniqueID]) return device;
        }
        return nil;
    });
    if (class_getClassMethod(device, @selector(systemPreferredCamera))) {
        TSCHookClass(device, @selector(systemPreferredCamera), ^AVCaptureDevice *(Class cls) { return TSCCamera.back; });
    }
    if (class_getClassMethod(device, @selector(userPreferredCamera))) {
        TSCHookClass(device, @selector(userPreferredCamera), ^AVCaptureDevice *(Class cls) { return TSCCamera.back; });
    }
    SEL devicesWithMediaType = NSSelectorFromString(@"devicesWithMediaType:");
    if (class_getClassMethod(device, devicesWithMediaType)) {
        TSCHookClass(device, devicesWithMediaType, ^NSArray *(Class cls, AVMediaType mediaType) {
            return TSCMatchingDevices(nil, mediaType, AVCaptureDevicePositionUnspecified);
        });
    }
    SEL devices = NSSelectorFromString(@"devices");
    if (class_getClassMethod(device, devices)) {
        TSCHookClass(device, devices, ^NSArray *(Class cls) {
            return TSCMatchingDevices(nil, nil, AVCaptureDevicePositionUnspecified);
        });
    }
    // The simulator never asks; the camera belongs to Tether, which the developer chose to use.
    TSCHookClass(device, @selector(authorizationStatusForMediaType:), ^AVAuthorizationStatus(Class cls, AVMediaType mediaType) {
        return AVAuthorizationStatusAuthorized;
    });
    TSCHookClass(device, @selector(requestAccessForMediaType:completionHandler:), ^(Class cls, AVMediaType mediaType, void (^handler)(BOOL)) {
        if (handler) dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{ handler(YES); });
    });

    Class discovery = [AVCaptureDeviceDiscoverySession class];
    original_discoverySession = TSCHookClass(discovery, @selector(discoverySessionWithDeviceTypes:mediaType:position:),
        ^AVCaptureDeviceDiscoverySession *(Class cls, NSArray *types, AVMediaType mediaType, AVCaptureDevicePosition position) {
            AVCaptureDeviceDiscoverySession *session = ((id(*)(id, SEL, id, id, NSInteger))original_discoverySession)(cls, @selector(discoverySessionWithDeviceTypes:mediaType:position:), types, mediaType, position);
            TSCDiscoveryRequest *request = [TSCDiscoveryRequest new];
            request.types = types;
            request.mediaType = mediaType;
            request.position = position;
            if (session) objc_setAssociatedObject(session, TSCDiscoveryKey, request, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            return session;
        });
    original_discoveryDevices = TSCHook(discovery, @selector(devices), ^NSArray *(AVCaptureDeviceDiscoverySession *session) {
        NSArray *real = ((NSArray *(*)(id, SEL))original_discoveryDevices)(session, @selector(devices));
        TSCDiscoveryRequest *request = objc_getAssociatedObject(session, TSCDiscoveryKey);
        if (!request) return real;
        NSArray *matches = TSCMatchingDevices(request.types, request.mediaType, request.position);
        if ([matches containsObject:TSCMicrophone.shared]) {
            // Do not let a system microphone take priority over the selected file.
            return matches;
        }
        return [real arrayByAddingObjectsFromArray:matches];
    });
    if ([discovery instancesRespondToSelector:@selector(supportedMultiCamDeviceSets)]) {
        TSCHook(discovery, @selector(supportedMultiCamDeviceSets), ^NSArray *(id session) { return @[]; });
    }
}

@implementation AVCaptureDeviceInput (TetherSimCamera)

/// Becomes `initWithDevice:error:`. For a simulated device, the instance being initialised becomes a
/// TSCInput instead of failing; anything else goes to AVFoundation.
- (instancetype)initForTetherWithDevice:(AVCaptureDevice *)device error:(NSError **)outError {
    if ([device isKindOfClass:[TSCCamera class]] || [device isKindOfClass:[TSCMicrophone class]]) {
        object_setClass(self, [TSCInput class]);
        objc_setAssociatedObject(self, TSCInputDeviceKey, device, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        return self;
    }
    return [self initForTetherWithDevice:device error:outError];
}

@end

static void TSCHookInput(void) {
    Class cls = [AVCaptureDeviceInput class];
    Method original = class_getInstanceMethod(cls, @selector(initWithDevice:error:));
    Method replacement = class_getInstanceMethod(cls, @selector(initForTetherWithDevice:error:));
    method_exchangeImplementations(original, replacement);
    // The class method may not go through initWithDevice:error:, so route it there.
    TSCHookClass(cls, @selector(deviceInputWithDevice:error:), ^AVCaptureDeviceInput *(Class inputClass, AVCaptureDevice *device, NSError **outError) {
        return [[AVCaptureDeviceInput alloc] initWithDevice:device error:outError];
    });
}

// MARK: - Loading

__attribute__((constructor))
static void TSCLoad(void) {
    NSString *feed = NSProcessInfo.processInfo.environment[@"TETHER_CAMERA_FEED"];
    if (feed.length == 0) return;
    for (Class cls in @[[TSCCamera class], [TSCFormat class], [TSCFrameRateRange class], [TSCInput class],
             [TSCMicrophone class], [TSCMicrophoneFormatDescription class],
             [TSCConnection class], [TSCResolvedPhotoSettings class], [TSCPhoto class]]) {
        TSCUseRootDealloc(cls);
    }
    TSCFindCaptureImages();
    TSCHookDiscovery();
    TSCHookInput();
    TSCHookSession();
    TSCHookOutputs();
    TSCHookMovieOutput();
    TSCHookPreviewLayer();
    os_log(TSCLog(), "Tether camera ready, reading %{public}@", feed);
}
