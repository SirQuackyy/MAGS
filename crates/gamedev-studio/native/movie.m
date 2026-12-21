// Called on the preview worker only. Synchronous extraction keeps the image
// generator and the private snapshot within the lifetime of a single request.
#import <AVFoundation/AVFoundation.h>
#import <CoreGraphics/CoreGraphics.h>

// Keep the pre-macOS 15 API for compatibility with the desktop deployment target.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
void *mags_movie_open(const char *file, double *duration) {
    @autoreleasepool {
        @try {
            NSURL *url = [NSURL fileURLWithPath:[NSString stringWithUTF8String:file]];
            NSDictionary *options = @{
                AVURLAssetReferenceRestrictionsKey: @(AVAssetReferenceRestrictionForbidAll)
            };
            AVURLAsset *asset = [AVURLAsset URLAssetWithURL:url options:options];
            *duration = CMTimeGetSeconds(asset.duration);
            if (!isfinite(*duration) || *duration <= 0 || *duration > 86400 ||
                ![asset tracksWithMediaType:AVMediaTypeVideo].count) return NULL;
            AVAssetImageGenerator *gen = [[AVAssetImageGenerator alloc] initWithAsset:asset];
            gen.appliesPreferredTrackTransform = YES;
            gen.maximumSize = CGSizeMake(720, 450);
            gen.requestedTimeToleranceBefore = CMTimeMake(1, 30);
            gen.requestedTimeToleranceAfter = CMTimeMake(1, 30);
            return (__bridge_retained void *)gen;
        } @catch (NSException *exception) {
            return NULL;
        }
    }
}

int mags_movie_sample(void *handle, double seconds, unsigned char *bgra, size_t capacity,
                      size_t *width, size_t *height, double *actual) {
    @autoreleasepool {
        CGImageRef frame = NULL;
        @try {
            AVAssetImageGenerator *gen = (__bridge AVAssetImageGenerator *)handle;
            CMTime t = kCMTimeInvalid;
            frame = [gen copyCGImageAtTime:CMTimeMakeWithSeconds(seconds, 60000)
                                actualTime:&t error:NULL];
            if (!frame || !CMTIME_IS_NUMERIC(t)) return 0;
            *actual = CMTimeGetSeconds(t);
            size_t w = CGImageGetWidth(frame), h = CGImageGetHeight(frame);
            if (!w || !h || w > 720 || h > 450 || 4*w*h > capacity) return 0;
            CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            if (!space) return 0;
            CGContextRef ctx = CGBitmapContextCreate(bgra, w, h, 8, 4*w, space,
                kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little);
            CGColorSpaceRelease(space);
            if (!ctx) return 0;
            CGContextDrawImage(ctx, CGRectMake(0, 0, w, h), frame);
            CGContextRelease(ctx);
            *width = w;
            *height = h;
            return 1;
        } @catch (NSException *exception) {
            return 0;
        } @finally {
            if (frame) CGImageRelease(frame);
        }
    }
}

void mags_movie_close(void *handle) {
    @autoreleasepool {
        (void)CFBridgingRelease(handle);
    }
}
#pragma clang diagnostic pop
