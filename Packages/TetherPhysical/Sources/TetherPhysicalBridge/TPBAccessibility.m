#import "TetherPhysicalBridge.h"

// The service sends NSKeyedArchiver data across the tunnel. Keep the class substitutions local
// to each decoder, and only decode the records needed for a tree. A web link can contain an
// NSURL and a label can be attributed text.

@implementation TPBAXReference

+ (BOOL)supportsSecureCoding { return YES; }

- (instancetype)initWithCoder:(NSCoder *)coder {
    if ((self = [super init])) {
        NSNumber *number = [coder decodeObjectOfClass:NSNumber.class forKey:@"objectID"];
        _objectID = number.unsignedLongLongValue;
        _pid = [coder decodeInt32ForKey:@"pid"];
        _application = [coder decodeBoolForKey:@"isApplicationElement"];
        if (_pid <= 0 || !_objectID || ![number isEqualToNumber:@(_objectID)]) return nil;
    }
    return self;
}

- (void)encodeWithCoder:(NSCoder *)coder { [self doesNotRecognizeSelector:_cmd]; }

@end

@implementation TPBAXResponse

+ (BOOL)supportsSecureCoding { return YES; }

- (instancetype)initWithCoder:(NSCoder *)coder {
    if ((self = [super init])) {
        _requestType = [coder decodeInt64ForKey:@"associatedRequestType"];
        _attribute = [coder decodeInt64ForKey:@"attribute"];
        _errorCode = [coder decodeInt64ForKey:@"error"];
        if (_errorCode) return self;
        if (_requestType == 2 || _requestType == 5) {
            _target = [coder decodeObjectOfClass:TPBAXReference.class forKey:@"associatedTranslationObject"];
        }
        if (_requestType == 4) {
            _result = [coder decodeObjectOfClass:TPBAXReference.class forKey:@"resultData"];
        } else if (_requestType == 11 || _requestType == 5 || _requestType == 2) {
            static NSSet<Class> *classes;
            static dispatch_once_t once;
            dispatch_once(&once, ^{
                classes = [NSSet setWithArray:@[TPBAXResponse.class, TPBAXReference.class, NSDictionary.class,
                                                NSArray.class, NSString.class, NSAttributedString.class, NSValue.class,
                                                NSNumber.class, NSUUID.class, NSURL.class, NSData.class, NSNull.class]];
            });
            _result = [coder decodeObjectOfClasses:classes forKey:@"resultData"];
        }
    }
    return self;
}

- (void)encodeWithCoder:(NSCoder *)coder { [self doesNotRecognizeSelector:_cmd]; }

@end

id TPBAXUnarchive(NSData *data, Class expected) {
    if (expected != TPBAXResponse.class && expected != NSString.class && expected != NSData.class) return nil;
    @try {
        NSKeyedUnarchiver *decoder = [[NSKeyedUnarchiver alloc] initForReadingFromData:data error:NULL];
        decoder.requiresSecureCoding = YES;
        decoder.decodingFailurePolicy = NSDecodingFailurePolicySetErrorAndReturn;
        if (expected == TPBAXResponse.class) {
            [decoder setClass:TPBAXReference.class forClassName:@"AXPTranslationObject"];
            [decoder setClass:TPBAXResponse.class forClassName:@"AXPTranslatorResponse"];
        }
        id value = [decoder decodeObjectOfClass:expected forKey:NSKeyedArchiveRootObjectKey];
        [decoder finishDecoding];
        return !decoder.error && [value isKindOfClass:expected] ? value : nil;
    } @catch (NSException *exception) {
        return nil;
    }
}
