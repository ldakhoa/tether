#import <Foundation/Foundation.h>

// Only a cold read proves persistence. The seed also reports whether the cache counted bytes.
NSString *checkPrivateNetwork(BOOL seed, BOOL *counted);
