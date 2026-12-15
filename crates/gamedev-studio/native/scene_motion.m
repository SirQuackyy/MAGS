#import <Foundation/Foundation.h>

// Only used while the GPUI window is actively sending Scene motion. Keep the
// system's normal display and idle sleep rules, including on a battery.
void *mags_scene_motion_begin(void) {
    @autoreleasepool {
        NSProcessInfo *process = NSProcessInfo.processInfo;
        if (process.thermalState >= NSProcessInfoThermalStateSerious) return NULL;
        id token = [process beginActivityWithOptions:
                        NSActivityUserInitiatedAllowingIdleSystemSleep | NSActivityLatencyCritical
                                              reason:@"Interactive MAGS Scene input"];
        return (__bridge_retained void *)token;
    }
}

void mags_scene_motion_end(void *token) {
    @autoreleasepool {
        [NSProcessInfo.processInfo endActivity:(__bridge_transfer id)token];
    }
}
