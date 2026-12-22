// Writes assets/Assets.car: one icon with a light and a dark version, which macOS switches and lights itself.
// Usage: car mark.png Assets.car
//
// Xcode's actool normally does this, but it only comes with the full Xcode. CoreUI, the private framework
// behind it, can save one icon in one appearance, so this saves two and files them under a single name.
// Build tool only: Brume itself never touches CoreUI. Look at the result after a macOS update changes it.
#import <AppKit/AppKit.h>
#import <dlfcn.h>
typedef struct { uint16_t attr, value; } Tok;
@protocol Icon <NSObject>
- (id)initWithName:(id)n withSize:(CGSize)s atScale:(double)c;
- (void)setAppearance:(id)a;
- (void)addLayer:(id)l;
- (void)setColors:(id)c andStops:(id)s;
- (void)setGradientStartPoint:(CGPoint)p;
- (void)setGradientEndPoint:(CGPoint)p;
- (void)setGradientType:(long long)t;
- (void)setImage:(CGImageRef)i;
- (void)setFrame:(CGRect)r;
- (void)setScale:(double)s;
- (void)setOpacity:(double)o;
- (void)setHasSpecular:(BOOL)b;
- (void)setShadowStyle:(long long)s;
- (void)setShadowOpacity:(double)o;
- (NSData *)dataRepresentationWithError:(NSError **)e;
@end
@protocol Store <NSObject>
- (id)initWithPath:(id)p;
- (BOOL)enumerateKeysAndObjectsUsingBlock:(void (^)(const Tok *, NSData *))b;
- (void)setKeyFormatData:(id)d;
- (void)setKeySemantics:(int)s;
- (void)setSchemaVersion:(uint32_t)v;
- (void)setStorageVersion:(uint32_t)v;
- (void)setRenditionCount:(uint32_t)n;
- (void)setDistilledInCoreUIVersion:(uint32_t)n;
- (void)setAppearanceIdentifier:(uint16_t)i forName:(id)n;
- (void)setAsset:(id)d forKey:(id)k;
- (void)setRenditionKey:(const Tok *)k hotSpot:(CGPoint)p forName:(const char *)n;
- (void)setDeploymentPlatform:(id)p;
- (void)setDeploymentPlatformVersion:(id)p;
- (void)setVersionString:(const char *)s;
- (void)setAuthoringTool:(id)t;
- (void)setUuid:(id)u;
- (BOOL)writeToDiskAndCompact:(BOOL)b;
@end
// Attributes of a catalog key, and the kinds of entry that matter here.
enum { ELEMENT = 1, PART = 2, APPEARANCE = 7, DIM2 = 9, LAYER = 11, SCALE = 12, LANGUAGE = 13, SIZE = 3, NAME = 17 };
enum { STACK = 1019, GROUP = 1020 };
enum { DARK = 1, LIGHT = 8, TINTED = 10 };

static id<Icon> make(NSString *c) { return (id<Icon>)[NSClassFromString(c) alloc]; }
static id<Icon> new(NSString *c) { return (id<Icon>)[(NSObject *)make(c) init]; }

/// One icon in one appearance, saved by CoreUI as a catalog of its own.
static NSData *icon(CGImageRef mark, BOOL dark) {
    double t = dark ? 0.192 : 1, b = dark ? 0.078 : 0.945;
    id<Icon> back = new(@"CUIMutableNamedGradient");
    [back setColors:@[ CFBridgingRelease(CGColorCreateSRGB(t, t, t, 1)), CFBridgingRelease(CGColorCreateSRGB(b, b, b, 1)) ] andStops:@[ @0, @1 ]];
    [back setGradientStartPoint:CGPointMake(0.5, 0)];
    [back setGradientEndPoint:CGPointMake(0.5, 1)];
    [back setGradientType:1];
    id<Icon> image = new(@"CUIMutableNamedLayerImage");
    [image setImage:mark];
    [image setFrame:CGRectMake(0, 0, 1024, 1024)];
    [image setOpacity:1];
    [image setScale:1];
    id<Icon> group = new(@"CUIMutableNamedIconLayerGroup");
    [group addLayer:image];
    [group setOpacity:1];
    [group setHasSpecular:YES];
    [group setShadowStyle:3];
    [group setShadowOpacity:0.5];
    id<Icon> stack = [make(@"CUIMutableNamedIconLayerStack") initWithName:@"AppIcon" withSize:CGSizeMake(1024, 1024) atScale:1];
    [stack setAppearance:dark ? @"NSAppearanceNameDarkAqua" : @"NSAppearanceNameAqua"];
    [stack addLayer:back];
    [stack addLayer:group];
    NSError *e = nil;
    NSData *d = [stack dataRepresentationWithError:&e];
    if (!d) { NSLog(@"%@", e); exit(1); }
    return d;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc != 3 || !dlopen("/System/Library/PrivateFrameworks/CoreUI.framework/CoreUI", RTLD_NOW)) return 1;
        CGImageRef mark = [NSBitmapImageRep imageRepWithData:[NSData dataWithContentsOfFile:@(argv[1])]].CGImage;
        if (!mark) return 1;
        NSString *path = @(argv[2]), *tmp = [path stringByAppendingString:@".part"];
        [NSFileManager.defaultManager removeItemAtPath:path error:nil];
        id<Store> out = [(id<Store>)[NSClassFromString(@"CUIMutableCommonAssetStorage") alloc] initWithPath:path];
        // The numbers Xcode writes for macOS icons.
        uint32_t format[] = {'kfmt', 0, 9, APPEARANCE, LANGUAGE, ELEMENT, PART, SIZE, NAME, DIM2, LAYER, SCALE};
        [out setKeyFormatData:[NSData dataWithBytes:format length:sizeof format]];
        [out setKeySemantics:1];
        [out setSchemaVersion:2];
        [out setStorageVersion:17];
        [out setDistilledInCoreUIVersion:975];
        [out setDeploymentPlatform:@"macosx"];
        [out setDeploymentPlatformVersion:@"15.4"];
        [out setVersionString:"Brume tools/car.m"];
        [out setAuthoringTool:@"Brume tools/car.m"];
        [out setUuid:NSUUID.UUID];
        NSDictionary *looks = @{ @"NSAppearanceNameSystem" : @0, @"NSAppearanceNameDarkAqua" : @(DARK), @"NSAppearanceNameAqua" : @(LIGHT), @"ISAppearanceTintable" : @(TINTED) };
        for (NSString *n in looks) [out setAppearanceIdentifier:[looks[n] intValue] forName:n];
        __block uint32_t count = 0;
        for (int dark = 0; dark < 2; dark++) {
            [icon(mark, dark) writeToFile:tmp atomically:YES];
            id<Store> in = [(id<Store>)[NSClassFromString(@"CUICommonAssetStorage") alloc] initWithPath:tmp];
            [in enumerateKeysAndObjectsUsingBlock:^(const Tok *k, NSData *entry) {
                uint16_t a[32] = {0};
                for (; k->attr; k++) if (k->attr < 32) a[k->attr] = k->value;
                NSMutableData *d = entry.mutableCopy;
                uint16_t *w = d.mutableBytes, kind = w[18];
                // Both files number their parts from 1, so each gets a range of its own, also where parts refer to each other.
                uint16_t shift = dark ? 200 : 100;
                if (kind == STACK || kind == GROUP)
                    for (size_t i = 92; i + 8 <= d.length / 2; i++)
                        if (w[i] == ELEMENT && w[i + 2] == PART && w[i + 4] == SCALE && w[i + 6] == NAME) w[i + 7] += shift;
                // Gradients refer to their colours by name. The new name has the same length.
                char *c = d.mutableBytes;
                if (dark) for (size_t i = 0; i + 9 <= d.length; i++) if (!memcmp(c + i, "AppIcon/G", 9)) memcpy(c + i, "AppDark/G", 9);
                uint16_t name = kind == STACK ? 7000 : a[NAME] + shift;
                uint16_t look[2] = {kind != STACK && kind != GROUP ? 0 : dark ? DARK : LIGHT, TINTED};
                for (int j = 0; j < (dark && look[0] ? 2 : 1); j++) {
                    uint16_t key[9] = {look[j], 0, a[ELEMENT], a[PART], 0, name, 0, 0, a[SCALE]};
                    [out setAsset:d forKey:[NSData dataWithBytes:key length:sizeof key]];
                    count++;
                }
                Tok id[] = {{ELEMENT, a[ELEMENT]}, {PART, a[PART]}, {NAME, name}, {0, 0}};
                if (!dark || kind != STACK) [out setRenditionKey:id hotSpot:CGPointZero forName:c + 40];
            }];
        }
        [NSFileManager.defaultManager removeItemAtPath:tmp error:nil];
        [out setRenditionCount:count];
        // Seven entries per version, and the dark stack and group again for tinted icons.
        if (count != 16 && count != 14 || ![out writeToDiskAndCompact:YES]) { fprintf(stderr, "unexpected catalog, %u entries\n", count); return 1; }
        printf("%u entries\n", count);
    }
}
