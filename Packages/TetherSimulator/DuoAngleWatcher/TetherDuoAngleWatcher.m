#import <Foundation/Foundation.h>
#include <dlfcn.h>
#include <errno.h>
#include <math.h>
#include <signal.h>
#include <stdio.h>
#include <unistd.h>

@protocol TetherAngleSample <NSObject>
- (float)angleDegrees;
@end

@protocol TetherAngleManager <NSObject>
+ (BOOL)isAvailable;
- (void)startAngleUpdatesToQueue:(NSOperationQueue *)queue
                         handler:(void (^)(id<TetherAngleSample> sample))handler;
- (void)stopAngleUpdates;
@end

static int angleUnavailable(void) {
    fputs("TetherDuoAngleWatcher: hinge angle unavailable\n", stderr);
    return 2;
}

int main(void) {
    @autoreleasepool {
        if (!dlopen("/System/Library/Frameworks/CoreMotion.framework/CoreMotion", RTLD_NOW)) {
            return angleUnavailable();
        }

        Class managerClass = NSClassFromString(@"CMAngleManager");
        Class sampleClass = NSClassFromString(@"CMAngle");
        if (![managerClass respondsToSelector:@selector(isAvailable)] ||
            ![managerClass instancesRespondToSelector:@selector(startAngleUpdatesToQueue:handler:)] ||
            ![managerClass instancesRespondToSelector:@selector(stopAngleUpdates)] ||
            ![sampleClass instancesRespondToSelector:@selector(angleDegrees)] ||
            ![(Class<TetherAngleManager>)managerClass isAvailable]) {
            return angleUnavailable();
        }
        id<TetherAngleManager> manager = [managerClass new];
        if (!manager) {
            return angleUnavailable();
        }

        // The parent can close stdout and stdin together when it exits.
        signal(SIGPIPE, SIG_IGN);
        NSOperationQueue *queue = [NSOperationQueue new];
        queue.maxConcurrentOperationCount = 1;
        __block double lastAngle = NAN;
        [manager startAngleUpdatesToQueue:queue handler:^(id<TetherAngleSample> sample) {
            if (![sample respondsToSelector:@selector(angleDegrees)]) {
                return;
            }
            double angle = (double)[sample angleDegrees];
            if (!isfinite(angle) || angle < 0 || angle > 180) {
                return;
            }
            if (isfinite(lastAngle) && fabs(angle - lastAngle) < 0.5) {
                return;
            }
            lastAngle = angle;
            printf("angle %.1f\n", angle == 0 ? 0.0 : angle);
            fflush(stdout);
        }];

        char buffer[128];
        ssize_t count;
        do {
            count = read(STDIN_FILENO, buffer, sizeof(buffer));
        } while (count > 0 || (count < 0 && errno == EINTR));

        [manager stopAngleUpdates];
        return 0;
    }
}
