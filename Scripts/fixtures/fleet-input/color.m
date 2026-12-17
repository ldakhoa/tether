#import <Foundation/Foundation.h>
#import <ImageIO/ImageIO.h>

// Decode only the harness's own Watch PNGs. Emit no pixel or image data.
int main(void) {
    @autoreleasepool {
        NSData *data = [NSFileHandle.fileHandleWithStandardInput readDataToEndOfFile];
        CGImageSourceRef source = CGImageSourceCreateWithData((__bridge CFDataRef)data, NULL);
        if (!source) return 1;
        CGImageRef image = CGImageSourceCreateImageAtIndex(source, 0, NULL);
        if (!image) return 1;
        unsigned char pixels[4 * 8 * 8] = {0};
        CGColorSpaceRef rgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef context = CGBitmapContextCreate(pixels, 8, 8, 8, 32, rgb,
            kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
        if (!context) return 1;
        CGContextDrawImage(context, CGRectMake(0, 0, 8, 8), image);
        int red = 0, blue = 0;
        for (int y = 2; y < 6; y++) {
            for (int x = 2; x < 6; x++) {
                unsigned char *p = pixels + 4 * (8 * y + x);
                red += p[0] > 220 && p[1] < 50 && p[2] < 50;
                blue += p[0] < 50 && p[1] < 50 && p[2] > 220;
            }
        }
        puts(red == 16 ? "red" : blue == 16 ? "blue" : "other");
        CGContextRelease(context);
        CGColorSpaceRelease(rgb);
        CGImageRelease(image);
        CFRelease(source);
        return 0;
    }
}
